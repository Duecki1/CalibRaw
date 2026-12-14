"""Prepare the RapidOne FLUX.2 Klein 4B removal graph for CalibRaw.

Run with Python 3.13 and onnx 1.23.2. Pass the original transformer.onnx
and the destination path. The external data file stays byte-identical.
"""

import argparse
import copy
import hashlib
from pathlib import Path

import onnx
from onnx import TensorProto, helper


def separate_projections(graph: onnx.GraphProto) -> None:
    """Emit Q, K, V and both MLP projections directly from their matrix rows.

    The pinned export concatenates all five projections, then immediately
    separates them again. Avoid that 594 MiB temporary at 1024px, as well
    as the intermediate copies. Each output row has its own quantization
    scales, so neither the dot products nor the stored weights change.
    """
    weights = {w.name: w for w in graph.initializer}
    nodes = []
    it = iter(graph.node)
    for node in it:
        if node.op_type != "MatMulNBits" or not any(
            a.name == "N" and a.i == 27648 for a in node.attribute
        ):
            nodes.append(node)
            continue
        split, qkv, gate, up = (next(it) for _ in range(4))
        assert split.op_type == qkv.op_type == "Split"
        assert gate.op_type == up.op_type == "Slice"
        matrices = [weights.pop(name) for name in node.input[1:]]
        outputs = [*qkv.output, gate.output[0], up.output[0]]
        start = 0
        for output, rows in zip(outputs, [3072, 3072, 3072, 9216, 9216], strict=True):
            part = copy.deepcopy(node)
            part.name += "_" + output
            part.output[0] = output
            next(a for a in part.attribute if a.name == "N").i = rows
            for index, matrix in enumerate(matrices, start=1):
                block = copy.deepcopy(matrix)
                block.name += "_" + output
                block.dims[0] = rows
                ext = {a.key: a for a in block.external_data}
                stride, remainder = divmod(int(ext["length"].value), matrix.dims[0])
                assert not remainder and matrix.dims[0] == 27648
                ext["offset"].value = str(int(ext["offset"].value) + stride * start)
                ext["length"].value = str(stride * rows)
                weights[block.name] = block
                part.input[index] = block.name
            nodes.append(part)
            start += rows
    del graph.node[:]
    graph.node.extend(nodes)
    used = {name for node in nodes for name in node.input}
    del graph.initializer[:]
    graph.initializer.extend(w for name, w in weights.items() if name in used)


def convert(source: Path, destination: Path) -> None:
    data = source.read_bytes()
    if hashlib.sha256(data).hexdigest() != "2f773423fe08fcfaf82c6ca80fcd03952e1d4097d0ed288d1129e52726de0071":
        raise ValueError("Expected the pinned RapidOne 8-bit removal transformer")
    model = onnx.load_from_string(data)
    # The half-precision graph produced non-finite activations on WebGPU.
    # Promote arithmetic, leaving the quantized weights and their on-disk
    # FP16 scales in place. ONNX Runtime folds the constant casts at load.
    separate_projections(model.graph)
    casts = []
    for weight in model.graph.initializer:
        if weight.data_type == TensorProto.FLOAT16:
            name = weight.name
            weight.name = name + "_storage"
            casts.append(helper.make_node("Cast", [weight.name], [name],
                                          to=TensorProto.FLOAT, name="convert_" + name))
    for value in model.graph.value_info:
        if value.type.tensor_type.elem_type == TensorProto.FLOAT16:
            value.type.tensor_type.elem_type = TensorProto.FLOAT
    for node in model.graph.node:
        for attr in node.attribute:
            if attr.name == "to" and attr.i == TensorProto.FLOAT16:
                attr.i = TensorProto.FLOAT
    casts.extend(model.graph.node)
    del model.graph.node[:]
    model.graph.node.extend(casts)
    model.doc_string = (
        "CalibRaw 2026-12-14. RapidOne FLUX.2 Klein 4B with fal removal LoRA. "
        "Switched transformer FP16 computation to float32 for WebGPU stability. Split fused projections to reduce peak memory. Apache-2.0."
    )
    destination.write_bytes(model.SerializeToString())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    convert(args.source, args.destination)
