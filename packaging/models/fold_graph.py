#!/usr/bin/env python3
"""Fold what a mask model's graph computes from constants alone, so that
devices do not do it again on every load.

Usage: python3 packaging/models/fold_graph.py INPUT.onnx OUTPUT.onnx

PyTorch's exporter writes shape arithmetic, window masks and position tables
as nodes. ONNX Runtime folds them each time it creates a session, and a phone
creates one for every job. On a Lenovo Tab M11 (Helio G88, ONNX Runtime 1.30.0)
session creation falls

- from 10 to 3 s for BiRefNet General-Lite (14,780 nodes to 2,198),
- from 4.5 to 0.9 s for the SAM 2.1 Tiny encoder (2,720 nodes to 505).

Big-LaMa's falls from 4.5 to 0.3 s on a desktop CPU (17,480 nodes to 3,024).

Three steps, none of which changes a weight:

1. A batch size left open in the export becomes 1, the only one CalibRaw runs.
   Big-LaMa's shape arithmetic depends on it and cannot be folded otherwise.
2. ONNX Runtime's basic graph optimizations without those that change the
   arithmetic or the layout (`FUSIONS`): constant folding and the removal of
   redundant nodes. The result keeps the published model's own operators, so
   each device fuses them for its provider as before, or not at all:
   CalibRaw's Windows CPU sessions of the SAM encoder run unfused
   (`quirks::sam_encoder_cpu_needs_unfused_graph`).
3. BiRefNet's decoder cuts the photo into a grid of patches with a Split per
   column, a Split per row, an Unsqueeze per patch and one Concat
   (`get_patches_batch` in BiRefNet's models/birefnet.py), 1,361 patches in
   all. Each cut becomes the Reshape, Transpose and Reshape it stands for. The
   WebGPU provider could not run those Splits in one shader
   (`WebGpuCpuNodes::BiRefNetDecoderSplits`). Models without the pattern skip
   this step.

The script runs both files on random input and fails when an output differs by
more than float32 rounding.

Requires: onnx 1.23.2, onnxruntime 1.31.1, numpy. Record the result's size and
SHA-256 in crates/calibraw-ai/src/registry/mod.rs.
"""

import os
import sys
import tempfile

import numpy as np
import onnx
import onnxruntime
from onnx import helper, numpy_helper, shape_inference

# ONNX Runtime's basic optimizations that fuse operators or move transposes, by
# the names their classes give in onnxruntime/core/optimizer (1.30.0); it
# ignores unknown names. Leaving them to each load costs a Tab M11 0.6 s for
# BiRefNet and 0.1 s for the SAM encoder.
FUSIONS = [
    "MatMulAddFusion",
    "TransposeOptimizer",
    "SliceConcatToSpaceToDepthFusion",
    "GeluFusionL1",
    "LayerNormFusionL1",
    "DivMulFusion",
    "FuseReluClip",
    "GemmSumFusion",
    "GemmTransposeFusion",
    "ConvAddFusion",
    "ConvMulFusion",
    "ConvBNFusion",
    "Pad_Fusion",
    "MatMul_BatchNormalization_Fusion",
]

# Largest difference accepted between the outputs of both files, relative to
# the largest magnitude of the output.
TOLERANCE = 1e-4


def cpu_session(path, level, optimized_path=None, disabled=()):
    options = onnxruntime.SessionOptions()
    options.graph_optimization_level = level
    options.log_severity_level = 3
    if optimized_path is not None:
        options.optimized_model_filepath = optimized_path
    return onnxruntime.InferenceSession(
        path, options, providers=["CPUExecutionProvider"], disabled_optimizers=list(disabled)
    )


def fix_batch_size(model):
    """Sets a first dimension of an input or output that is open to 1."""
    for tensor in [*model.graph.input, *model.graph.output]:
        batch = tensor.type.tensor_type.shape.dim[0]
        if not batch.HasField("dim_value"):
            batch.dim_value = 1


def fold_constants(source):
    """The model at `source` for a batch of 1, with its constant nodes folded."""
    with tempfile.TemporaryDirectory() as folder:
        fixed = os.path.join(folder, "fixed.onnx")
        folded = os.path.join(folder, "folded.onnx")
        model = onnx.load(source)
        fix_batch_size(model)
        onnx.save(model, fixed)
        level = onnxruntime.GraphOptimizationLevel.ORT_ENABLE_BASIC
        cpu_session(fixed, level, folded, FUSIONS)
        return onnx.load(folded)


def axis_of(node):
    for attribute in node.attribute:
        if attribute.name == "axis":
            return helper.get_attribute_value(attribute)
    return 0


class PatchCut:
    """A Concat of patches cut from one [channels, height, width] tensor:
    column by column, each from top to bottom, along the channel axis."""

    def __init__(self, concat, producers, constants, shapes):
        patches = []
        for name in concat.input:
            unsqueeze = producers.get(name)
            if unsqueeze is None or unsqueeze.op_type != "Unsqueeze":
                raise LookupError
            axes = constants.get(unsqueeze.input[1])
            if axes is None or numpy_helper.to_array(axes).ravel().tolist() != [0]:
                raise LookupError
            patches.append(unsqueeze.input[0])

        row_splits = []
        for patch in patches:
            split = producers.get(patch)
            if split is None or split.op_type != "Split" or axis_of(split) not in (-2, 1):
                raise LookupError
            if not any(split is known for known in row_splits):
                row_splits.append(split)

        columns = [split.input[0] for split in row_splits]
        column_split = producers.get(columns[0])
        if (
            column_split is not None
            and column_split.op_type == "Split"
            and axis_of(column_split) in (-1, 2)
        ):
            source = column_split.input[0]
            expected_columns = list(column_split.output)
        else:
            source = columns[0]
            expected_columns = [source]
        if columns != expected_columns:
            raise ValueError(f"{concat.name}: its columns are not in order")
        if patches != [patch for split in row_splits for patch in split.output]:
            raise ValueError(f"{concat.name}: its patches are not in order")

        self.name = concat.name
        self.output = concat.output[0]
        self.source = source
        self.channels, self.height, self.width = shapes[source]
        self.rows, self.columns = len(row_splits[0].output), len(columns)
        if self.height % self.rows or self.width % self.columns:
            raise ValueError(f"{concat.name}: its patches differ in size")

    def nodes_and_constants(self):
        patch = [self.height // self.rows, self.width // self.columns]
        grid = [self.channels, self.rows, patch[0], self.columns, patch[1]]
        stacked = [1, self.channels * self.rows * self.columns, *patch]
        name = self.name
        constants = [
            numpy_helper.from_array(np.array(grid, np.int64), f"{name}/grid"),
            numpy_helper.from_array(np.array(stacked, np.int64), f"{name}/stacked"),
        ]
        nodes = [
            helper.make_node(
                "Reshape", [self.source, f"{name}/grid"], [f"{name}/cells"], f"{name}/ToGrid"
            ),
            helper.make_node(
                "Transpose",
                [f"{name}/cells"],
                [f"{name}/patches"],
                f"{name}/ToPatches",
                perm=[3, 1, 0, 2, 4],
            ),
            helper.make_node(
                "Reshape", [f"{name}/patches", f"{name}/stacked"], [self.output], f"{name}/Stack"
            ),
        ]
        return nodes, constants


def rewrite_patch_cuts(model):
    """Replaces every `PatchCut` in `model`; returns how many there were."""
    graph = model.graph
    producers = {output: node for node in graph.node for output in node.output}
    constants = {tensor.name: tensor for tensor in graph.initializer}
    inferred = shape_inference.infer_shapes(model).graph
    shapes = {
        info.name: [dimension.dim_value for dimension in info.type.tensor_type.shape.dim]
        for info in [*inferred.value_info, *inferred.input]
    }
    nodes = []
    cuts = 0
    for node in graph.node:
        cut = None
        if node.op_type == "Concat" and axis_of(node) == 1:
            try:
                cut = PatchCut(node, producers, constants, shapes)
            except LookupError:
                pass
        if cut is None:
            nodes.append(node)
            continue
        cut_nodes, cut_constants = cut.nodes_and_constants()
        nodes.extend(cut_nodes)
        graph.initializer.extend(cut_constants)
        cuts += 1
    if cuts:
        keep_used(graph, nodes)
    return cuts


def keep_used(graph, nodes):
    """Sets the graph's nodes to those of `nodes` an output depends on, and
    drops the constants no node reads."""
    used = {output.name for output in graph.output}
    kept = []
    for node in reversed(nodes):
        if any(output in used for output in node.output):
            used.update(node.input)
            kept.append(node)
    constants = [tensor for tensor in graph.initializer if tensor.name in used]
    del graph.node[:]
    graph.node.extend(reversed(kept))
    del graph.initializer[:]
    graph.initializer.extend(constants)


def drop_unused_domains(model):
    """ONNX Runtime declares every operator set it knows; keep those in use."""
    used = {node.domain for node in model.graph.node}
    if used - {"", "ai.onnx"}:
        raise ValueError(f"the folded graph uses operators outside ONNX: {used}")
    imports = [opset for opset in model.opset_import if opset.domain in ("", "ai.onnx")]
    del model.opset_import[:]
    model.opset_import.extend(imports)


def operators(graph):
    """The operators of `graph` and of the branches of its If nodes."""
    found = set()
    for node in graph.node:
        found.add(node.op_type)
        for attribute in node.attribute:
            if attribute.type == onnx.AttributeProto.GRAPH:
                found |= operators(attribute.g)
    return found


def check_operators(source, model):
    """Fails when a fusion missing from `FUSIONS` added an operator."""
    added = operators(model.graph) - operators(source.graph) - {"Reshape", "Transpose"}
    if added:
        raise ValueError(f"the folded graph has operators the source has not: {added}")


def check_outputs(source, result):
    level = onnxruntime.GraphOptimizationLevel.ORT_ENABLE_ALL
    sessions = [cpu_session(path, level) for path in (source, result)]
    generator = np.random.default_rng(0)
    feeds = {
        tensor.name: generator.standard_normal(tensor.shape).astype(np.float32)
        for tensor in sessions[1].get_inputs()
    }
    names = [tensor.name for tensor in sessions[0].get_outputs()]
    expected, actual = (session.run(names, feeds) for session in sessions)
    for name, before, after in zip(names, expected, actual, strict=True):
        largest = float(np.abs(before - after).max() / max(float(np.abs(before).max()), 1e-12))
        print(f"{name} {list(before.shape)}: largest relative difference {largest:.2e}")
        if not largest <= TOLERANCE:
            raise ValueError(f"{name} changed")


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    source, result = sys.argv[1:]
    published = onnx.load(source, load_external_data=False)
    model = fold_constants(source)
    cuts = rewrite_patch_cuts(model)
    drop_unused_domains(model)
    check_operators(published, model)
    del model.graph.value_info[:]
    onnx.checker.check_model(model)
    onnx.save(model, result)
    print(f"{len(published.graph.node)} nodes to {len(model.graph.node)}, {cuts} patch cuts rewritten")
    check_outputs(source, result)


if __name__ == "__main__":
    main()
