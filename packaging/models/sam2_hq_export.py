#!/usr/bin/env python3
"""Export HQ-SAM 2 (SAM 2.1 Hiera Large with the HQ mask decoder) to an
encoder and a decoder ONNX with the interface of CalibRaw's SAM 2.1 Tiny
files, for the Medium and High object-selection qualities.

Usage: python3 packaging/models/sam2_hq_export.py SAM_HQ2_DIR CHECKPOINT OUTPUT_DIR CHECK.png...

- SAM_HQ2_DIR: the sam-hq2 folder of https://github.com/SysCV/sam-hq at
  e696978d60352dc9a26b12631cd91781502c6546; its `sam2` package builds the
  model. Apache-2.0.
- CHECKPOINT: sam2.1_hq_hiera_large.pt from
  https://huggingface.co/lkeab/hq-sam/tree/09b02a333b37772133eff3997bdba997867374b7
  (898,844,313 bytes). Apache-2.0, as the sam-hq2 README states for the
  HQ-SAM 2 checkpoints.
- CHECK.png: photos to check the export on, for example Demo photos
  developed to PNG. Each is stretched to 1024 x 1024 as CalibRaw does.
- Python 3.12 with torch 2.15, onnx 1.23.2, onnxruntime 1.32.0, hydra-core
  1.3.8, iopath, numpy and pillow.

The wrappers follow samexporter's export_sam2.py (MIT,
https://github.com/vietanhdev/samexporter), which made the Tiny files:

- sam2.1-hq-hiera-large.encoder.onnx takes `image`, 1 x 3 x 1024 x 1024 RGB
  normalized with the ImageNet mean and deviation, and returns
  `high_res_feats_0` (1 x 32 x 256 x 256), `high_res_feats_1`
  (1 x 64 x 128 x 128) and `image_embed` (1 x 256 x 64 x 64), the image
  embedding with SAM's no-memory embedding added.
- sam2.1-hq-hiera-large.decoder.onnx takes those three, `point_coords`
  (1 x N x 2, pixels of the 1024 frame), `point_labels` (1 x N: 1 foreground,
  0 background, 2 and 3 box corners, -1 none), `mask_input` (1 x 1 x 256 x
  256 logits of the previous mask) and `has_mask_input` (1), and returns
  `masks` (1 x 3 x 256 x 256 logits clamped to +-32) and `iou_predictions`
  (1 x 3). Each mask is HQ-SAM 2's default output: SAM's multimask logits
  plus the HQ token's logits (`hq_token_only=False`).

The export checks each ONNX file on the ONNX Runtime CPU provider against
the PyTorch wrapper, and the wrapper against HQ-SAM 2's own
SAM2ImagePredictor, on every CHECK photo.

Record each result's size and SHA-256 in crates/calibraw-ai/src/registry/mod.rs.
"""

import hashlib
import os
import sys

import numpy as np
import onnxruntime
import torch
from PIL import Image
from torch import nn

EDGE = 1024
MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32)
STD = np.array([0.229, 0.224, 0.225], dtype=np.float32)
# CalibRaw's decoder input always holds this many points, padded with -1.
PROMPTS = 32


class Encoder(nn.Module):
    def __init__(self, model):
        super().__init__()
        self.model = model

    def forward(self, image):
        backbone = self.model.image_encoder(image)
        decoder = self.model.sam_mask_decoder
        backbone["backbone_fpn"][0] = decoder.conv_s0(backbone["backbone_fpn"][0])
        backbone["backbone_fpn"][1] = decoder.conv_s1(backbone["backbone_fpn"][1])
        levels = self.model.num_feature_levels
        maps = backbone["backbone_fpn"][-levels:]
        sizes = [(pos.shape[-2], pos.shape[-1]) for pos in backbone["vision_pos_enc"][-levels:]]
        feats = [x.flatten(2).permute(2, 0, 1) for x in maps]
        feats[-1] = feats[-1] + self.model.no_mem_embed
        out = [f.permute(1, 2, 0).reshape(1, -1, *s) for f, s in zip(feats[::-1], sizes[::-1])][::-1]
        return out[0], out[1], out[2]


class Decoder(nn.Module):
    def __init__(self, model):
        super().__init__()
        self.model = model
        self.prompt_encoder = model.sam_prompt_encoder
        self.mask_decoder = model.sam_mask_decoder

    def forward(self, image_embed, high_res_feats_0, high_res_feats_1, point_coords, point_labels,
                mask_input, has_mask_input):
        sparse = self.embed_points(point_coords, point_labels)
        dense = has_mask_input * self.prompt_encoder.mask_downscaling(mask_input)
        dense = dense + (1 - has_mask_input) * self.prompt_encoder.no_mask_embed.weight.reshape(1, -1, 1, 1)
        masks, iou, _, _ = self.mask_decoder(
            image_embeddings=image_embed,
            image_pe=self.prompt_encoder.get_dense_pe(),
            sparse_prompt_embeddings=sparse,
            dense_prompt_embeddings=dense,
            multimask_output=True,
            repeat_image=False,
            high_res_features=[high_res_feats_0, high_res_feats_1],
            hq_token_only=False,
        )
        return torch.clamp(masks, -32.0, 32.0), iou

    def embed_points(self, coords, labels):
        # As samexporter: SAM's pixel-centre offset, one padding point, and
        # the point embeddings selected by label.
        coords = coords + 0.5
        coords = torch.cat([coords, torch.zeros((coords.shape[0], 1, 2))], dim=1)
        labels = torch.cat([labels, -torch.ones((labels.shape[0], 1))], dim=1)
        coords = coords / self.model.image_size
        embedding = self.prompt_encoder.pe_layer._pe_encoding(coords)
        labels = labels.unsqueeze(-1).expand_as(embedding)
        embedding = embedding * (labels != -1)
        embedding = embedding + self.prompt_encoder.not_a_point_embed.weight * (labels == -1)
        for i in range(self.prompt_encoder.num_point_embeddings):
            embedding = embedding + self.prompt_encoder.point_embeddings[i].weight * (labels == i)
        return embedding


def load_model(sam_hq2_dir, checkpoint):
    sys.path.insert(0, sam_hq2_dir)
    from sam2.build_sam import build_sam2

    return build_sam2("configs/sam2.1/sam2.1_hq_hiera_l.yaml", checkpoint, device="cpu").eval()


def stretched_input(path):
    image = Image.open(path).convert("RGB").resize((EDGE, EDGE), Image.LANCZOS)
    pixels = (np.asarray(image, dtype=np.float32) / 255.0 - MEAN) / STD
    return image, np.ascontiguousarray(pixels.transpose(2, 0, 1)[None])


def prompts(rng):
    """A painted area's prompts as CalibRaw builds them: foreground points
    inside a box, background points outside it, the box corners, then -1."""
    x0, y0 = rng.uniform(150, 450, 2)
    x1, y1 = x0 + rng.uniform(250, 500), y0 + rng.uniform(250, 500)
    fg = np.stack([rng.uniform(x0 + 40, x1 - 40, 14), rng.uniform(y0 + 40, y1 - 40, 14)], 1)
    bg = np.array([[x0 - 60, y0 - 60], [x1 + 60, y1 + 60], [x0 - 60, y1 + 60], [x1 + 60, y0 - 60]])
    points = np.concatenate([fg, bg, [[x0, y0], [x1, y1]]]).clip(0, EDGE - 1)
    labels = np.array([1.0] * len(fg) + [0.0] * len(bg) + [2.0, 3.0])
    used = len(points)
    coords = np.zeros((1, PROMPTS, 2), np.float32)
    padded = -np.ones((1, PROMPTS), np.float32)
    coords[0, :used] = points
    padded[0, :used] = labels
    return coords, padded, used


def compare(label, expected, actual):
    expected, actual = np.asarray(expected), np.asarray(actual)
    error = float(np.abs(expected - actual).max())
    agree = float(((expected > 0) == (actual > 0)).mean()) if expected.ndim == 4 else 1.0
    print(f"  {label}: max error {error:.2e}, mask agreement {agree:.5f}")
    return error, agree


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as file:
        for block in iter(lambda: file.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def main():
    if len(sys.argv) < 5:
        sys.exit(__doc__)
    sam_hq2_dir, checkpoint, output_dir, checks = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
    os.makedirs(output_dir, exist_ok=True)
    model = load_model(sam_hq2_dir, checkpoint)
    encoder, decoder = Encoder(model).eval(), Decoder(model).eval()
    encoder_path = os.path.join(output_dir, "sam2.1-hq-hiera-large.encoder.onnx")
    decoder_path = os.path.join(output_dir, "sam2.1-hq-hiera-large.decoder.onnx")

    image = torch.randn(1, 3, EDGE, EDGE)
    with torch.no_grad():
        torch.onnx.export(encoder, image, encoder_path, opset_version=18, do_constant_folding=True,
                          input_names=["image"],
                          output_names=["high_res_feats_0", "high_res_feats_1", "image_embed"], dynamo=False)
        feats = encoder(image)
        coords, labels, _ = prompts(np.random.default_rng(0))
        mask = torch.zeros(1, 1, 256, 256)
        decoder_inputs = (feats[2], feats[0], feats[1], torch.from_numpy(coords), torch.from_numpy(labels),
                          mask, torch.tensor([0.0]))
        torch.onnx.export(
            decoder, decoder_inputs, decoder_path, opset_version=18, do_constant_folding=True,
            input_names=["image_embed", "high_res_feats_0", "high_res_feats_1", "point_coords", "point_labels",
                         "mask_input", "has_mask_input"],
            output_names=["masks", "iou_predictions"],
            dynamic_axes={"point_coords": {0: "num_labels", 1: "num_points"},
                          "point_labels": {0: "num_labels", 1: "num_points"},
                          "mask_input": {0: "num_labels"}, "has_mask_input": {0: "num_labels"}},
            dynamo=False)

    from sam2.sam2_image_predictor import SAM2ImagePredictor

    predictor = SAM2ImagePredictor(model)
    cpu = ["CPUExecutionProvider"]
    encoder_session = onnxruntime.InferenceSession(encoder_path, providers=cpu)
    decoder_session = onnxruntime.InferenceSession(decoder_path, providers=cpu)
    rng = np.random.default_rng(1)
    worst_agreement = 1.0
    for path in checks:
        print(path)
        resized, pixels = stretched_input(path)
        with torch.no_grad():
            reference = [t.numpy() for t in encoder(torch.from_numpy(pixels))]
        onnx_feats = encoder_session.run(None, {"image": pixels})
        for name, ref, got in zip(("high_res_feats_0", "high_res_feats_1", "image_embed"), reference, onnx_feats):
            compare(name, ref, got)
        for round_ in range(3):
            coords, labels, used = prompts(rng)
            previous = round_ == 2
            mask_input = (rng.standard_normal((1, 1, 256, 256)) * 4).astype(np.float32) if previous else \
                np.zeros((1, 1, 256, 256), np.float32)
            flag = np.array([1.0 if previous else 0.0], np.float32)
            inputs = (reference[2], reference[0], reference[1], coords, labels, mask_input, flag)
            with torch.no_grad():
                wrapped = [t.numpy() for t in decoder(*map(torch.from_numpy, inputs))]
            names = [i.name for i in decoder_session.get_inputs()]
            onnx_masks, onnx_iou = decoder_session.run(None, dict(zip(names, inputs)))
            _, agree = compare(f"decoder round {round_} masks", wrapped[0], onnx_masks)
            compare(f"decoder round {round_} scores", wrapped[1], onnx_iou)
            worst_agreement = min(worst_agreement, agree)

            if previous:
                continue
            # The wrapper against HQ-SAM 2's predictor, without padding points.
            predictor.set_image(np.asarray(resized))
            with torch.no_grad():
                unpadded = (reference[2], reference[0], reference[1], coords[:, :used], labels[:, :used],
                            mask_input, flag)
                wrapped = [t.numpy() for t in decoder(*map(torch.from_numpy, unpadded))]
                _, iou, low = predictor.predict(point_coords=coords[0, :used], point_labels=labels[0, :used],
                                                multimask_output=True, return_logits=True)
            # The image is already 1024 x 1024, so the predictor's
            # coordinates and resize match the wrapper's.
            compare(f"predictor round {round_} masks", low[None], wrapped[0])

    for path in (encoder_path, decoder_path):
        print(f"{os.path.basename(path)}: {os.path.getsize(path)} bytes, SHA-256 {sha256(path)}")
    if worst_agreement < 0.999:
        sys.exit(f"ONNX masks disagree with PyTorch on {1 - worst_agreement:.4%} of pixels")


if __name__ == "__main__":
    main()
