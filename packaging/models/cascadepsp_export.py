#!/usr/bin/env python3
"""Export one pass of CascadePSP's refinement network to ONNX, for the High
object-selection quality.

Usage: python3 packaging/models/cascadepsp_export.py CASCADEPSP_DIR CHECKPOINT OUTPUT.onnx IMAGE.png MASK.png...

- CASCADEPSP_DIR: the segmentation-refinement folder of
  https://github.com/hkchengrex/CascadePSP at
  481847c8f20d11e036c2b29d0be290aa8fa26071. MIT.
- CHECKPOINT: the `model` file of the v1.0 release,
  https://github.com/hkchengrex/CascadePSP/releases/download/v1.0/model
  (271,067,364 bytes, MD5 7478d4a9c42ab52beb6d7e9683402fe0 as
  segmentation_refinement/download.py checks). MIT.
- IMAGE.png MASK.png: pairs of a photo crop and a coarse 8-bit mask of an
  object in it, for example a Demo photo and its SAM object mask.
- Python 3.12 with torch 2.15, torchvision, onnx 1.23.2, onnxruntime 1.32.0,
  numpy and pillow.

CalibRaw runs CascadePSP's fast mode (`Refiner.refine(fast=True)`, the
global step only) on the box around a mask. That step runs the network's
three passes in one call (`RefinementModule.forward`), each a full ResNet-50
over the image, the mask and the previous pass's guides. As one graph, the
WebGPU provider keeps every pass's buffers until the run ends: 7.4 GB above
idle at 720 x 720. So the export holds one pass, with every head, and
CalibRaw runs it three times:

1. guides `seg`, `seg`: keep `coarse`;
2. guides `coarse`, `coarse`: keep `coarse` and `medium`;
3. guides those two: keep `refined`, the result.

This is the network's own computation; the heads a pass does not need are
computed and dropped. The first convolution is split into one over the
image and one over the masks, whose sum is the same, because the WebGPU
provider computed it wrongly over six channels.

The image is `image`, 1 x 3 x H x W RGB normalized with the ImageNet mean
and deviation; `mask`, `guide_coarse` and `guide_medium` are 1 x 1 x H x W
in [-1, 1], the mask -1 for background and 1 for the object (CascadePSP
thresholds the coarse mask at one half). The outputs are 1 x 1 x H x W:
`coarse` and `medium`, the tanh of the stride-8 and stride-4 heads scaled to
the input, and `refined`, the probability that each pixel belongs to the
object (`pred_224`).

H and W may be any multiples of 48. The PSP module pools the stride-8
features in bins of 1, 2, 3 and 6 (`AdaptiveAvgPool2d`), which ONNX has no
operator for at a free size; when the features divide by 6 each bin is an
exact mean over equal blocks, which the export writes as a reshape and a
mean. CalibRaw scales the crop to a long side of up to 912, smaller where
the input would exceed 720 x 720 pixels, and pads each side to a multiple of
48 at the right and bottom, with 0 in the image and -1 in the mask and
guides, as CascadePSP pads to a multiple of 8.

The export checks the ONNX file on the ONNX Runtime CPU provider against
PyTorch's `RefinementModule` at long sides of 576, 720 and 912, and the
912 result against CascadePSP's own fast mode, on every pair.

Record the result's size and SHA-256 in crates/calibraw-ai/src/registry/mod.rs.
"""

import hashlib
import os
import sys

import numpy as np
import onnxruntime
import torch
import torch.nn.functional as F
from PIL import Image

EDGES = (576, 720, 912)
MULTIPLE = 48
MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32)
STD = np.array([0.229, 0.224, 0.225], dtype=np.float32)


class BlockMean(torch.nn.Module):
    """`AdaptiveAvgPool2d(bins)` for features whose sides divide by `bins`."""

    def __init__(self, bins):
        super().__init__()
        self.bins = bins

    def forward(self, x):
        # The mean over each bin's rows, then over its columns.
        n, c, h, w = x.shape
        s = self.bins
        rows = x.reshape(n * c, s, h // s, w).mean(dim=2)
        return rows.reshape(n * c, s, s, w // s).mean(dim=3).reshape(n, c, s, s)


class Pass(torch.nn.Module):
    """One pass of `RefinementModule.forward` with every head."""

    def __init__(self, model):
        super().__init__()
        self.model = model
        # The ResNet's first convolution, over the image and the three masks,
        # as one over the image plus one over the masks. Over all six
        # channels the WebGPU plugin provider (onnxruntime-ep-webgpu 0.4.0)
        # applied the wrong weights; over three it is right, as in the SAM
        # encoders.
        weight = model.feats.conv1.weight.detach()
        self.stem_image = torch.nn.Conv2d(3, 64, 7, stride=2, padding=3, bias=False)
        self.stem_masks = torch.nn.Conv2d(3, 64, 7, stride=2, padding=3, bias=False)
        self.stem_image.weight.data.copy_(weight[:, :3])
        self.stem_masks.weight.data.copy_(weight[:, 3:])

    def features(self, image, masks):
        """`ResNet.forward` with the split first convolution."""
        feats = self.model.feats
        f_1 = self.stem_image(image) + self.stem_masks(masks)
        f_2 = feats.layer1(feats.maxpool(feats.relu(feats.bn1(f_1))))
        return feats.layer4(feats.layer3(feats.layer2(f_2))), f_1, f_2

    def forward(self, image, mask, guide_coarse, guide_medium):
        m = self.model
        f, f_1, f_2 = self.features(image, torch.cat((mask, guide_coarse, guide_medium), 1))
        p = m.psp(f)
        coarse = torch.tanh(F.interpolate(m.final_28(p), scale_factor=8, mode="bilinear", align_corners=False))
        p = m.up_1(p, f_2)
        medium = torch.tanh(F.interpolate(m.final_56(p), scale_factor=4, mode="bilinear", align_corners=False))
        p = m.up_2(p, f_1)
        p = m.up_3(p, image)
        p = F.relu(m.final_11(torch.cat([p, image], 1)))
        return coarse, medium, torch.sigmoid(m.final_21(p))


def load_model(cascadepsp_dir, checkpoint):
    sys.path.insert(0, cascadepsp_dir)
    from segmentation_refinement.models.psp.pspnet import RefinementModule

    model = RefinementModule()
    state = torch.load(checkpoint, map_location="cpu")
    # The checkpoint was saved from DataParallel: drop "module.".
    model.load_state_dict({key[7:]: value for key, value in state.items()})
    return model.eval()


def exportable(model):
    """A copy of `model` whose PSP pooling exports at any multiple of 48."""
    import copy

    model = copy.deepcopy(model)
    for stage, bins in zip(model.psp.stages, (1, 2, 3, 6)):
        stage[0] = BlockMean(bins)
    return model


def fitted_inputs(image, mask, edge):
    """The crop scaled to `edge` on its longer side (bicubic up, box down, as
    the fast mode's bicubic and area) and padded to multiples of 48."""
    width, height = image.size
    scale = edge / max(width, height)
    size = (max(1, round(width * scale)), max(1, round(height * scale)))
    padded = tuple(-(-side // MULTIPLE) * MULTIPLE for side in size)
    resample = Image.BICUBIC if scale > 1 else Image.BOX
    pixels = (np.asarray(image.resize(size, resample), dtype=np.float32) / 255.0 - MEAN) / STD
    binary = Image.fromarray(np.where(np.asarray(mask) > 127, 255, 0).astype(np.uint8))
    coarse = np.asarray(binary.resize(size, Image.BILINEAR if scale > 1 else Image.BOX), dtype=np.float32)
    padded_image = np.zeros((1, 3, padded[1], padded[0]), np.float32)
    padded_mask = -np.ones((1, 1, padded[1], padded[0]), np.float32)
    padded_image[0, :, : size[1], : size[0]] = pixels.transpose(2, 0, 1)
    padded_mask[0, 0, : size[1], : size[0]] = coarse / 127.5 - 1.0
    return padded_image, padded_mask, size


def three_passes(session, image, mask):
    def run(guide_coarse, guide_medium):
        return session.run(None, {"image": image, "mask": mask, "guide_coarse": guide_coarse,
                                  "guide_medium": guide_medium})

    coarse = run(mask, mask)[0]
    coarse, medium, _ = run(coarse, coarse)
    return run(coarse, medium)[2]


def restored(refined, size, original):
    """The refined content scaled back to the crop."""
    content = Image.fromarray(refined[0, 0, : size[1], : size[0]].astype(np.float32), mode="F")
    return np.asarray(content.resize(original, Image.BILINEAR))


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as file:
        for block in iter(lambda: file.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def main():
    if len(sys.argv) < 6 or len(sys.argv) % 2:
        sys.exit(__doc__)
    cascadepsp_dir, checkpoint, output = sys.argv[1:4]
    pairs = list(zip(sys.argv[4::2], sys.argv[5::2]))
    model = load_model(cascadepsp_dir, checkpoint)

    side = torch.zeros(1, 1, 720, 576)
    names = ["image", "mask", "guide_coarse", "guide_medium"]
    axes = {name: {2: "height", 3: "width"} for name in names + ["coarse", "medium", "refined"]}
    with torch.no_grad():
        torch.onnx.export(Pass(exportable(model)).eval(), (torch.zeros(1, 3, 720, 576), side, side, side), output,
                          opset_version=18, do_constant_folding=True, input_names=names,
                          output_names=["coarse", "medium", "refined"], dynamic_axes=axes, dynamo=False)

    from segmentation_refinement.eval_helper import process_im_single_pass
    from torchvision import transforms

    session = onnxruntime.InferenceSession(output, providers=["CPUExecutionProvider"])
    to_image = transforms.Compose([transforms.ToTensor(), transforms.Normalize(MEAN.tolist(), STD.tolist())])
    worst = 1.0
    for image_path, mask_path in pairs:
        image = Image.open(image_path).convert("RGB")
        mask = Image.open(mask_path).convert("L").resize(image.size, Image.BILINEAR)
        print(image_path)
        for edge in EDGES:
            padded_image, padded_mask, size = fitted_inputs(image, mask, edge)
            with torch.no_grad():
                reference = model(torch.from_numpy(padded_image), torch.from_numpy(padded_mask))["pred_224"].numpy()
            refined = three_passes(session, padded_image, padded_mask)
            agree = float(((reference > 0.5) == (refined > 0.5)).mean())
            worst = min(worst, agree)
            print(f"  {edge} ({padded_image.shape[3]} x {padded_image.shape[2]}): ONNX max error "
                  f"{np.abs(reference - refined).max():.2e}, agreement {agree:.5f}")

        # The 912 result against CascadePSP's fast mode, both thresholded.
        binary = (np.asarray(mask) > 127).astype(np.float32)
        with torch.no_grad():
            fast = process_im_single_pass(model, to_image(image)[None],
                                          torch.from_numpy(binary * 2 - 1)[None, None], 900)[0, 0].numpy()
        ours = restored(refined, size, image.size)
        a, b = fast > 0.5, ours > 0.5
        print(f"  912 against fast mode at 900: IoU {(a & b).sum() / max((a | b).sum(), 1):.4f}, "
              f"mean difference {np.abs(fast - ours).mean():.4f}")

    print(f"{os.path.basename(output)}: {os.path.getsize(output)} bytes, SHA-256 {sha256(output)}")
    if worst < 0.999:
        sys.exit(f"ONNX disagrees with PyTorch on {1 - worst:.4%} of pixels")


if __name__ == "__main__":
    main()
