#!/usr/bin/env python3
"""Export Depth Anything 3 Metric Large (DA3METRIC-LARGE) to ONNX.

Usage:
    python3 packaging/models/da3metric_large_export.py MODEL.safetensors OUT.onnx CHECK.jpg

- MODEL.safetensors: model.safetensors of
  huggingface.co/depth-anything/DA3METRIC-LARGE at revision
  4010e39f3634a45bc60553321fb49fb760bd594e (SHA-256
  bbea5b0b3ee389849cffa7ddae89de064a90abd2b055fc5aa99aac68db324776).
- CHECK.jpg: any photo. The export runs it on the ONNX Runtime CPU provider at
  multiple landscape and portrait sizes and compares both `predicted_depth` and
  `sky` against PyTorch.
- Python 3.12+ with torch, safetensors, onnx, onnxscript, onnxruntime and pillow.

The model takes `pixel_values`, 1 x 3 x H x W RGB normalized with the ImageNet
mean and standard deviation (H and W multiples of 14), and returns:
- `predicted_depth`, 1 x H x W canonical metric depth (`exp` activation;
  multiply by `focal_px / 300.0` for metric metres);
- `sky`, 1 x H x W raw sky score (`relu` activation; upstream classifies
  `sky < 0.3` as non-sky).

Upstream's random-sampled quantile sky clamping (`_process_mono_sky_estimation`)
is intentionally omitted from the ONNX graph so the export is deterministic;
CalibRaw handles sky clamping and camera construction in Rust.

Large float32 weights (>= 4096 values) are stored as float16 and cast back to
float32 in the graph, halving the download (~1.34 GB -> ~668 MB) while keeping
float32 compute on both CPU and WebGPU. Attention is exported as plain eager
MatMul + Softmax so `packaging/models/attention_blocks.py` can rewrite it into
blocks that fit WebGPU's 160 MiB buffer reuse limit and bound CPU peak RAM.

DA3METRIC-LARGE is licensed under Apache-2.0; publish the export with a copy of
the Apache-2.0 license.

CalibRaw downloads OUT.onnx rewritten by
`packaging/models/attention_blocks.py OUT.onnx FINAL.onnx heads 16 16`, which
lowers WebGPU peak VRAM at 1008 x 672 from 5030 to 3550 MiB (and at 756 x 504
from 2932 to 2522 MiB) while matching CPU output to 6.3e-6 relative depth
difference. On CPU with graph optimizations disabled (keeping float16 weights
unfolded), peak RAM above idle is 1.0 GiB at 504 x 336, 1.2 GiB at 756 x 504
and 1.5 GiB at 1008 x 672. Record the size and SHA-256 of FINAL.onnx in
crates/calibraw-ai/src/registry/mod.rs.
"""

import os
import sys
import time

import numpy as np
import onnx
import onnxruntime
import torch
import torch.nn.functional as F
from onnx import TensorProto, helper, numpy_helper
from onnxruntime.tools.symbolic_shape_infer import SymbolicShapeInference
from PIL import Image
from safetensors.torch import load_file
from torch import nn

MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32)
STD = np.array([0.229, 0.224, 0.225], dtype=np.float32)
PATCH_SIZE = 14
OUT_LAYERS = (4, 11, 17, 23)
FLOAT16_MIN_VALUES = 4096
# Landscape and portrait sizes spanning Low (504), Medium (756) and High (1008).
CHECK_SIZES = [(336, 504), (504, 336), (504, 756), (672, 1008), (1008, 672)]


class LayerScale(nn.Module):
    def __init__(self, dim: int):
        super().__init__()
        self.gamma = nn.Parameter(torch.ones(dim))

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return x * self.gamma


class EagerAttention(nn.Module):
    def __init__(self, dim: int = 1024, num_heads: int = 16):
        super().__init__()
        self.num_heads = num_heads
        self.head_dim = dim // num_heads
        self.scale = self.head_dim**-0.5
        self.qkv = nn.Linear(dim, dim * 3, bias=True)
        self.proj = nn.Linear(dim, dim, bias=True)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        b, n, c = x.shape
        qkv = self.qkv(x).reshape(b, n, 3, self.num_heads, self.head_dim).permute(2, 0, 3, 1, 4)
        q, k, v = qkv[0], qkv[1], qkv[2]
        attn = torch.matmul(q, k.transpose(-2, -1)) * self.scale
        attn = torch.softmax(attn, dim=-1)
        out = torch.matmul(attn, v).transpose(1, 2).reshape(b, n, c)
        return self.proj(out)


class Mlp(nn.Module):
    def __init__(self, dim: int = 1024, hidden: int = 4096):
        super().__init__()
        self.fc1 = nn.Linear(dim, hidden, bias=True)
        self.fc2 = nn.Linear(hidden, dim, bias=True)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.fc2(F.gelu(self.fc1(x)))


class Block(nn.Module):
    def __init__(self, dim: int = 1024, num_heads: int = 16):
        super().__init__()
        # DINOv2 ViT-L blocks use eps=1e-6 while the final backbone norm uses 1e-5.
        self.norm1 = nn.LayerNorm(dim, eps=1e-6)
        self.attn = EagerAttention(dim, num_heads)
        self.ls1 = LayerScale(dim)
        self.norm2 = nn.LayerNorm(dim, eps=1e-6)
        self.mlp = Mlp(dim, dim * 4)
        self.ls2 = LayerScale(dim)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        x = x + self.ls1(self.attn(self.norm1(x)))
        x = x + self.ls2(self.mlp(self.norm2(x)))
        return x


class PatchEmbed(nn.Module):
    def __init__(self, dim: int = 1024):
        super().__init__()
        self.proj = nn.Conv2d(3, dim, kernel_size=PATCH_SIZE, stride=PATCH_SIZE)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.proj(x).flatten(2).transpose(1, 2)


class DinoV2ViTL(nn.Module):
    def __init__(self):
        super().__init__()
        dim = 1024
        self.cls_token = nn.Parameter(torch.zeros(1, 1, dim))
        self.pos_embed = nn.Parameter(torch.zeros(1, 1 + 37 * 37, dim))
        self.patch_embed = PatchEmbed(dim)
        self.blocks = nn.ModuleList([Block(dim, 16) for _ in range(24)])
        self.norm = nn.LayerNorm(dim, eps=1e-5)
        self.use_scale_offset = False

    def interpolate_pos_encoding(self, ph: torch.Tensor, pw: torch.Tensor) -> torch.Tensor:
        class_pos = self.pos_embed[:, :1]
        patch_pos = self.pos_embed[:, 1:].reshape(1, 37, 37, 1024).permute(0, 3, 1, 2)
        if self.use_scale_offset:
            patch_pos = F.interpolate(
                patch_pos,
                scale_factor=((int(ph) + 0.1) / 37.0, (int(pw) + 0.1) / 37.0),
                mode="bicubic",
                align_corners=False,
            )
        else:
            # Exported as cubic Resize to (ph, pw), then rewritten by
            # `apply_pos_embed_offset` to exact DINOv2 scale_factor=((ph+0.1)/37, (pw+0.1)/37).
            patch_pos = F.interpolate(
                patch_pos,
                size=(ph, pw),
                mode="bicubic",
                align_corners=False,
            )
        patch_pos = patch_pos.permute(0, 2, 3, 1).reshape(1, -1, 1024)
        return torch.cat([class_pos, patch_pos], dim=1)

    def forward(self, x: torch.Tensor):
        h, w = x.shape[2], x.shape[3]
        ph, pw = h // PATCH_SIZE, w // PATCH_SIZE
        tokens = self.patch_embed(x)
        cls = self.cls_token.expand(x.shape[0], -1, -1)
        tokens = torch.cat([cls, tokens], dim=1)
        tokens = tokens + self.interpolate_pos_encoding(ph, pw)
        feats = []
        for idx, blk in enumerate(self.blocks):
            tokens = blk(tokens)
            if idx in OUT_LAYERS:
                feats.append(self.norm(tokens)[:, 1:, :])
        return feats


class ResidualConvUnit(nn.Module):
    def __init__(self, features: int):
        super().__init__()
        self.conv1 = nn.Conv2d(features, features, 3, 1, 1, bias=True)
        self.conv2 = nn.Conv2d(features, features, 3, 1, 1, bias=True)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        out = self.conv2(F.relu(self.conv1(F.relu(x))))
        return out + x


class FeatureFusionBlock(nn.Module):
    def __init__(self, features: int, has_residual: bool = True):
        super().__init__()
        self.resConfUnit1 = ResidualConvUnit(features) if has_residual else None
        self.resConfUnit2 = ResidualConvUnit(features)
        self.out_conv = nn.Conv2d(features, features, 1, 1, 0, bias=True)

    def forward(self, x: torch.Tensor, lateral: torch.Tensor | None = None, size=None) -> torch.Tensor:
        y = x
        if self.resConfUnit1 is not None and lateral is not None:
            y = y + self.resConfUnit1(lateral)
        y = self.resConfUnit2(y)
        if size is None:
            y = F.interpolate(y, scale_factor=2.0, mode="bilinear", align_corners=True)
        else:
            y = F.interpolate(y, size=size, mode="bilinear", align_corners=True)
        return self.out_conv(y)


class DPTHead(nn.Module):
    def __init__(self):
        super().__init__()
        out_channels = (256, 512, 1024, 1024)
        features = 256
        self.projects = nn.ModuleList(
            [nn.Conv2d(1024, oc, kernel_size=1, stride=1, padding=0) for oc in out_channels]
        )
        self.resize_layers = nn.ModuleList(
            [
                nn.ConvTranspose2d(256, 256, kernel_size=4, stride=4, padding=0),
                nn.ConvTranspose2d(512, 512, kernel_size=2, stride=2, padding=0),
                nn.Identity(),
                nn.Conv2d(1024, 1024, kernel_size=3, stride=2, padding=1),
            ]
        )
        scratch = nn.Module()
        scratch.layer1_rn = nn.Conv2d(256, features, 3, 1, 1, bias=False)
        scratch.layer2_rn = nn.Conv2d(512, features, 3, 1, 1, bias=False)
        scratch.layer3_rn = nn.Conv2d(1024, features, 3, 1, 1, bias=False)
        scratch.layer4_rn = nn.Conv2d(1024, features, 3, 1, 1, bias=False)
        scratch.refinenet1 = FeatureFusionBlock(features, has_residual=True)
        scratch.refinenet2 = FeatureFusionBlock(features, has_residual=True)
        scratch.refinenet3 = FeatureFusionBlock(features, has_residual=True)
        scratch.refinenet4 = FeatureFusionBlock(features, has_residual=False)
        scratch.output_conv1 = nn.Conv2d(features, features // 2, 3, 1, 1)
        scratch.output_conv2 = nn.Sequential(
            nn.Conv2d(features // 2, 32, 3, 1, 1),
            nn.ReLU(inplace=False),
            nn.Conv2d(32, 1, 1, 1, 0),
        )
        scratch.sky_output_conv2 = nn.Sequential(
            nn.Conv2d(features // 2, 32, 3, 1, 1),
            nn.ReLU(inplace=False),
            nn.Conv2d(32, 1, 1, 1, 0),
        )
        self.scratch = scratch

    def forward(self, feats, h: torch.Tensor, w: torch.Tensor):
        b = feats[0].shape[0]
        ph, pw = h // PATCH_SIZE, w // PATCH_SIZE
        resized = []
        for idx in range(4):
            x = feats[idx].permute(0, 2, 1).contiguous().reshape(b, 1024, ph, pw)
            x = self.projects[idx](x)
            x = self.resize_layers[idx](x)
            resized.append(x)
        l1 = self.scratch.layer1_rn(resized[0])
        l2 = self.scratch.layer2_rn(resized[1])
        l3 = self.scratch.layer3_rn(resized[2])
        l4 = self.scratch.layer4_rn(resized[3])
        out = self.scratch.refinenet4(l4, size=(l3.shape[2], l3.shape[3]))
        out = self.scratch.refinenet3(out, l3, size=(l2.shape[2], l2.shape[3]))
        out = self.scratch.refinenet2(out, l2, size=(l1.shape[2], l1.shape[3]))
        out = self.scratch.refinenet1(out, l1)
        fused = self.scratch.output_conv1(out)
        fused = F.interpolate(fused, size=(h, w), mode="bilinear", align_corners=True)
        depth = torch.exp(self.scratch.output_conv2(fused)).squeeze(1)
        sky = F.relu(self.scratch.sky_output_conv2(fused)).squeeze(1)
        return depth, sky


class DA3MetricLarge(nn.Module):
    def __init__(self):
        super().__init__()
        self.backbone = nn.Module()
        self.backbone.pretrained = DinoV2ViTL()
        self.head = DPTHead()

    def forward(self, pixel_values: torch.Tensor):
        h, w = pixel_values.shape[2], pixel_values.shape[3]
        feats = self.backbone.pretrained(pixel_values)
        return self.head(feats, h, w)


def load_weights(checkpoint: str) -> DA3MetricLarge:
    state = load_file(checkpoint)
    stripped = {
        (k[len("model.") :] if k.startswith("model.") else k): v for k, v in state.items()
    }
    model = DA3MetricLarge()
    model.load_state_dict(stripped, strict=True)
    return model.eval()


def apply_pos_embed_offset(model: onnx.ModelProto, offset: float = 0.1) -> onnx.ModelProto:
    """Rewrite the single cubic Resize of pos_embed to match DINOv2's
    `interpolate_offset = 0.1` scale_factor ((ph + 0.1) / 37, (pw + 0.1) / 37).
    """
    graph = model.graph
    cubic_nodes = [
        n
        for n in graph.node
        if n.op_type == "Resize"
        and any(a.name == "mode" and helper.get_attribute_value(a) == b"cubic" for a in n.attribute)
    ]
    assert len(cubic_nodes) == 1, f"expected 1 cubic Resize node, found {len(cubic_nodes)}"
    node = cubic_nodes[0]
    sizes_name = node.input[3]
    assert sizes_name, "cubic Resize must use sizes input before rewrite"

    add_const = numpy_helper.from_array(
        np.array([0.0, 0.0, offset, offset], dtype=np.float32), "pos_embed_scale/offset"
    )
    div_const = numpy_helper.from_array(
        np.array([1.0, 1024.0, 37.0, 37.0], dtype=np.float32), "pos_embed_scale/base"
    )
    graph.initializer.extend([add_const, div_const])

    scale_nodes = [
        helper.make_node("Cast", [sizes_name], ["pos_embed_scale/sizes_f32"], to=TensorProto.FLOAT),
        helper.make_node(
            "Add", ["pos_embed_scale/sizes_f32", add_const.name], ["pos_embed_scale/shifted"]
        ),
        helper.make_node(
            "Div", ["pos_embed_scale/shifted", div_const.name], ["pos_embed_scale/scales"]
        ),
    ]
    # Replace Resize inputs [X, roi, '', sizes] with [X, '', scales]
    node.input[1] = ""
    node.input[2] = "pos_embed_scale/scales"
    del node.input[3:]
    # Remove sizes-only attribute keep_aspect_ratio_policy if present.
    kept_attrs = [a for a in node.attribute if a.name != "keep_aspect_ratio_policy"]
    del node.attribute[:]
    node.attribute.extend(kept_attrs)

    idx = list(graph.node).index(node)
    new_nodes = list(graph.node[:idx]) + scale_nodes + list(graph.node[idx:])
    del graph.node[:]
    graph.node.extend(new_nodes)
    return model


def float16_weights(model: onnx.ModelProto) -> onnx.ModelProto:
    """Store large float32 initializers as float16, each cast back to float32."""
    graph = model.graph
    graph_inputs = {value.name for value in graph.input}
    initializers, casts = [], []
    for initializer in graph.initializer:
        weights = numpy_helper.to_array(initializer)
        if (
            initializer.data_type != TensorProto.FLOAT
            or weights.size < FLOAT16_MIN_VALUES
            or initializer.name in graph_inputs
            or np.abs(weights).max() >= np.finfo(np.float16).max
        ):
            initializers.append(initializer)
            continue
        stored = numpy_helper.from_array(weights.astype(np.float16), initializer.name + ".float16")
        initializers.append(stored)
        casts.append(
            helper.make_node(
                "Cast", [stored.name], [initializer.name], to=TensorProto.FLOAT, name=stored.name
            )
        )
    del graph.initializer[:]
    graph.initializer.extend(initializers)
    nodes = list(graph.node)
    del graph.node[:]
    graph.node.extend(casts + nodes)
    return model


def preprocess(photo: Image.Image, height: int, width: int) -> np.ndarray:
    resized = np.asarray(photo.resize((width, height), Image.Resampling.LANCZOS), np.float32) / 255.0
    return np.ascontiguousarray(((resized - MEAN) / STD).transpose(2, 0, 1)[None])


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    checkpoint, output, check = sys.argv[1:4]
    torch.set_grad_enabled(False)
    photo = Image.open(check).convert("RGB")
    model = load_weights(checkpoint)

    expected = {}
    model.backbone.pretrained.use_scale_offset = True
    for size in CHECK_SIZES:
        d, s = model(torch.from_numpy(preprocess(photo, *size)))
        expected[size] = (d.numpy(), s.numpy())
    model.backbone.pretrained.use_scale_offset = False

    # Export with dynamic height and width (multiples of 14).
    example = torch.from_numpy(preprocess(photo, 504, 756))
    h_dim = torch.export.Dim("height_patches", min=1, max=256) * PATCH_SIZE
    w_dim = torch.export.Dim("width_patches", min=1, max=256) * PATCH_SIZE
    torch.onnx.export(
        model,
        (example,),
        output,
        input_names=["pixel_values"],
        output_names=["predicted_depth", "sky"],
        dynamic_shapes={"pixel_values": {2: h_dim, 3: w_dim}},
        opset_version=18,
        dynamo=True,
    )

    # Inline external data if dynamo emitted a .data sidecar, apply exact
    # DINOv2 pos_embed scale offset, convert large weights to float16, run
    # symbolic shape inference, and save as one file.
    exported = onnx.load(output)
    data_sidecar = output + ".data"
    if os.path.exists(data_sidecar):
        os.remove(data_sidecar)
    exported = apply_pos_embed_offset(exported)
    converted = float16_weights(exported)
    try:
        converted = SymbolicShapeInference.infer_shapes(converted, auto_merge=True)
    except Exception as error:
        print(f"symbolic shape inference skipped: {error!r}")
    onnx.save(converted, output)
    onnx.checker.check_model(output)

    session = onnxruntime.InferenceSession(output, providers=["CPUExecutionProvider"])
    for size in CHECK_SIZES:
        started = time.perf_counter()
        depth, sky = session.run(None, {"pixel_values": preprocess(photo, *size)})
        elapsed = time.perf_counter() - started
        exp_depth, exp_sky = expected[size]
        assert depth.shape == exp_depth.shape, (depth.shape, exp_depth.shape)
        assert sky.shape == exp_sky.shape, (sky.shape, exp_sky.shape)
        rel_depth = np.abs(depth - exp_depth).max() / max(float(np.abs(exp_depth).max()), 1e-6)
        abs_sky = float(np.abs(sky - exp_sky).max())
        print(
            f"ONNX {size[1]}x{size[0]}: {elapsed:.2f} s, "
            f"depth max rel diff {rel_depth:.2e}, sky max abs diff {abs_sky:.2e}"
        )
        assert rel_depth < 5e-3, f"depth mismatch {rel_depth}"
        assert abs_sky < 2e-2, f"sky mismatch {abs_sky}"
    print(f"wrote {output} ({os.path.getsize(output)} bytes)")


if __name__ == "__main__":
    main()
