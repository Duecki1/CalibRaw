Based on crates.io naga 30.0.2. Recheck these patches when updating wgpu.

The SPIR-V writer uses OpImageQuerySize for layer counts on storage and
multisampled images. It emits aggregate layout decorations only for types
reachable from uniform buffers, storage buffers and immediates. Naga shares
one type ID across address spaces, so keep buffer aggregate types out of
mutable shader locals and workgroup variables. When updating Naga, check the
generated binaries with spirv-val, including the RAW finishing pass, preview
histogram, Dehaze, Relight, image lights, Glow and Lens Blur.

The SPIR-V image bounds check uses the coordinate component type for its
constant one. Unsigned texture coordinates require unsigned constituents
in the vector subtracted from the image dimensions.

naga 30 reads the layer count of 2D and cube array textures from the
GetDimensions output that follows the spatial dimensions, so the HLSL layer
query patch CalibRaw carried on 29.0.4 was dropped. Its output for the storage
and sampled 2D arrays that Glow and Lens Blur query matches the patched 29.0.4
writer. Upstream still reads `z` for 1D arrays, which CalibRaw does not use.
