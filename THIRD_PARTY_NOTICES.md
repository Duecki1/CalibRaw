# Third-party notices

CalibRaw
Copyright (C) 2026 Duecki and CalibRaw contributors

CalibRaw is licensed under GPL-3.0-or-later; see [COPYING](COPYING). Code adapted
from darktable, Ansel, and GIMP retains the upstream authors' copyright and
compatible GPL terms. This includes RAW reconstruction and view-transform
algorithms, plus clone/heal behavior and the perceptual Laplace healing solver.
RapidRAW influenced the interface and workflow, but its AGPL-3.0 source is not
part of CalibRaw.

Third-party libraries, models, and profile databases retain their own licenses.
See the third-party notices below and the complete resolved Rust dependency
terms in the generated `THIRD_PARTY_LICENSES.md` release bundle.
Names and trademarks belong to their owners; attribution does not imply
endorsement.

CalibRaw is GPL-3.0-or-later software, but it uses adapted source, data, native
libraries, and optional downloaded AI models from other projects. Those works
retain their own copyright and license terms. A name below identifies
provenance; it does not imply sponsorship or endorsement of CalibRaw.

## Adapted source and algorithms

### darktable 5.6.0

The following CalibRaw implementations were adapted from or validated directly
against darktable release 5.6.0:

- Bayer RCD demosaicing in `crates/calibraw-gpu/src/shaders/pass1.wgsl` through
  `pass4.wgsl`, based on `src/iop/demosaicing/rcd.c` and its OpenCL kernels.
- Markesteijn X-Trans demosaicing and dual-demosaic behavior in
  `crates/calibraw-gpu/src/shaders/xtrans/`, `xtrans_demosaic.wgsl`, and
  `xtrans_finish.wgsl`, based on
  `src/iop/demosaicing/xtrans.c`, `dual.c`, and their OpenCL kernels.
- LCh highlight reconstruction in
  `crates/calibraw-gpu/src/shaders/highlights.wgsl`, based on
  `src/iop/highlights.c` and `data/kernels/basic.cl`.
- The opposed estimate of guided highlight reconstruction in
  `crates/calibraw-gpu/src/shaders/highlights.wgsl` and its segmentation-based
  chroma in
  `crates/calibraw-core/src/pipeline/raw_loader/highlight_model/segments.rs`,
  based on `src/iop/hlreconstruct/opposed.c`, `segbased.c` and
  `segmentation.c`.
- The sigmoid display transform in `crates/calibraw-core/src/pipeline/sigmoid.rs`
  and `crates/calibraw-gpu/src/shaders/tonemap.wgsl`, based on
  `src/iop/sigmoid.c` and `data/kernels/sigmoid.cl`, with the rendering
  primaries of its "smooth" preset, computed as `src/common/custom_primaries.c`
  does. The idea of these primaries is Troy Sobotka's AgX.
- The desaturation of colours with a negative channel in
  `crates/calibraw-gpu/src/shaders/color.wgsl`, based on
  `_desaturate_negative_values` in `src/iop/sigmoid.c`.
- The exposure of Fujifilm's dynamic range modes in
  `crates/calibraw-core/src/pipeline/raw_loader/libraw_loader.rs`, based on
  `_check_highlight_preservation` in `src/common/exif.cc`.
- HDR merge frame weighting (weights proportional to collected light, the
  highlight envelope and its saturation margin) in
  `crates/calibraw-core/src/pipeline/hdr.rs`, based on
  `src/control/jobs/control_jobs.c`.
- The white-preserving matrix of the Calibration primaries in
  `crates/calibraw-core/src/pipeline/calibration.rs`, which converts working
  RGB to XYZ through the adjusted primaries and back through the original
  ones, as `src/iop/primaries.c` does.

Copyright (C) 2010-2026 darktable developers and the authors named in the
upstream files. darktable is GPL-3.0-or-later. The referenced source is in the
[darktable 5.6.0 tree](https://github.com/darktable-org/darktable/tree/release-5.6.0).

RCD credits Luis Sanz Rodríguez, Ingo Weyrich, Hanno Schwalm, and the original
RCD-Demosaicing project. Dual demosaicing credits Ingo Weyrich and Hanno
Schwalm.
Markesteijn demosaicing credits Frank Markesteijn, as adapted through dcraw and
darktable. Their applicable notices are retained through the darktable notice.

### Ansel and dcraw

The XYZ-to-camera normalization and related temperature/tint conventions in
`crates/calibraw-core/src/pipeline/raw_loader/libraw_loader.rs` follow darktable
and the related Ansel/dcraw implementations. CalibRaw's former Ansel-derived
highlight path was subsequently replaced by the darktable 5.6.0 implementation
documented above.

Ansel and the relevant adapted source are GPL-3.0-or-later. The implementation
was reviewed at Ansel revision
[`17343ac785c067be88b33ba141c5a80bdcaab1b6`](https://github.com/aurelienpierreeng/ansel/tree/17343ac785c067be88b33ba141c5a80bdcaab1b6).

### ART

The Calibration primaries in `crates/calibraw-core/src/pipeline/calibration.rs`
follow the primaries mode of ART's channel mixer (`get_mixer_matrix` in
`src/engine/ipchmixer.cc`): each working-space primary is rotated about the
white point in CIE xy and scaled in its distance from it, with ART's slider
ranges, after the four-color matrix method of Y. Ohno and J. E. Hardis, "Four-Color
Matrix Method for Correction of Tristimulus Colorimeters", Proc. IS&T Fifth Color
Imaging Conference (1997). The matrix keeps white as darktable's does, and
neighbouring primaries are kept from rotating apart past what one slider alone
reaches.

Copyright (C) 2019-2026 Alberto Griggio. ART is GPL-3.0-or-later. The
implementation was reviewed at ART revision
[`9429cd370a9ccc2c91f8a8e200d9b081c366bb70`](https://github.com/artraweditor/ART/tree/9429cd370a9ccc2c91f8a8e200d9b081c366bb70).

### GIMP 3.0.4

The clone/heal behavior and checkerboard Gauss-Seidel/SOR perceptual Laplace
solver in `crates/calibraw-ai/src/models/remove/retouch.rs` and
`crates/calibraw-ai/src/models/remove/retouch/heal_solver.rs` are adapted from
`app/paint/gimpheal.c` in GIMP 3.0.4.

Copyright GIMP contributors. GIMP 3.0.4 and this adaptation are
GPL-3.0-or-later. See the pinned
[`gimpheal.c`](https://gitlab.gnome.org/GNOME/gimp/-/blob/GIMP_3_0_4/app/paint/gimpheal.c)
and [GIMP license](https://www.gimp.org/docs/userfaq.html#legal).

### RapidRAW design reference

RapidRAW influenced parts of CalibRaw's interface and workflow. No RapidRAW source
code is included or adapted. RapidRAW itself is AGPL-3.0.

### halation-dctl design reference

The highlight-only halation approximation in
`crates/calibraw-gpu/src/shaders/creative_effects.wgsl` follows the blur and
frequency-separation approach of
[hotgluebanjo/halation-dctl](https://github.com/hotgluebanjo/halation-dctl).
It is an independent implementation; no halation-dctl source is included.

### HDR merge and focus stacking design references

These are independent implementations; no source from the projects below is
included.

- `crates/calibraw-core/src/pipeline/hdr.rs` measures each frame's exposure
  ratio from pixels both frames expose well, as
  [HDRMerge](https://github.com/jcelaya/hdrmerge) (GPL-3.0-or-later) does, and
  rejects motion against the reference frame block by block after the robust
  merge of [HDR+](https://github.com/timothybrooks/hdr-plus) (MIT).
- `crates/calibraw-core/src/pipeline/focus_stack.rs` selects each pyramid
  coefficient from the most salient frame and limits the result to the range the
  frames measured, following
  [focus-stack](https://github.com/PetteriAimonen/focus-stack) (MIT).

### OpenCV (panorama merge)

`crates/calibraw-core/src/pipeline/panorama/` adapts parts of
[OpenCV](https://github.com/opencv/opencv) 4.x:

- `features.rs` ports SIFT from `modules/features2d/src/sift.dispatch.cpp` and
  `sift.simd.hpp` (Apache-2.0; Copyright (C) 2009, Willow Garage Inc.; Copyright
  (C) 2020, Intel Corporation), which derive from Rob Hess's SIFT implementation
  under the notice below.
- `maxflow.rs` ports the Boykov–Kolmogorov max-flow of `GCGraph`
  (`modules/imgproc/src/gcgraph.hpp`, Copyright (C) 2000, Intel Corporation).
- `matching.rs`, `camera.rs`, `exposure.rs`, `seams.rs`, `blend.rs` and
  `projection.rs` follow the stitching module (`modules/stitching`, Copyright (C)
  2000-2008, Intel Corporation; Copyright (C) 2009, Willow Garage Inc.): pair
  verification, the focal length from homographies (ported), initial rotations
  from a maximum spanning tree, the ray bundle-adjustment cost, wave correction,
  the gain-compensation objective, the colour graph-cut seam cost,
  multi-band accumulation and the projection formulas.

`gcgraph.hpp` and the stitching module are distributed under OpenCV's 3-clause BSD
license:

> Redistribution and use in source and binary forms, with or without modification,
> are permitted provided that the following conditions are met:
>
> * Redistribution's of source code must retain the above copyright notice,
>   this list of conditions and the following disclaimer.
> * Redistribution's in binary form must reproduce the above copyright notice,
>   this list of conditions and the following disclaimer in the documentation
>   and/or other materials provided with the distribution.
> * The name of the copyright holders may not be used to endorse or promote products
>   derived from this software without specific prior written permission.
>
> This software is provided by the copyright holders and contributors "as is" and
> any express or implied warranties, including, but not limited to, the implied
> warranties of merchantability and fitness for a particular purpose are disclaimed.
> In no event shall the Intel Corporation or contributors be liable for any direct,
> indirect, incidental, special, exemplary, or consequential damages
> (including, but not limited to, procurement of substitute goods or services;
> loss of use, data, or profits; or business interruption) however caused
> and on any theory of liability, whether in contract, strict liability,
> or tort (including negligence or otherwise) arising in any way out of
> the use of this software, even if advised of the possibility of such damage.

The SIFT sources are licensed under the
[Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0); CalibRaw's port
keeps the scalar path, works on float images in [0, 1], does not double the image
first and normalizes descriptors as RootSIFT. Rob Hess's original notice:

> Copyright (c) 2006-2010, Rob Hess <hess@eecs.oregonstate.edu>
> All rights reserved.
>
> The following patent has been issued for methods embodied in this software:
> "Method and apparatus for identifying scale invariant features in an image and
> use of same for locating an object in an image," David G. Lowe, US Patent
> 6,711,293 (March 23, 2004). Provisional application filed March 8, 1999.
> Assignee: The University of British Columbia. (The patent expired in March 2020.)
>
> Redistribution and use in source and binary forms, with or without modification,
> are permitted provided that the following conditions are met:
>
> * Redistributions of source code must retain the above copyright and patent
>   notices, this list of conditions and the following disclaimer.
> * Redistributions in binary form must reproduce the above copyright notice, this
>   list of conditions and the following disclaimer in the documentation and/or
>   other materials provided with the distribution.
> * Neither the name of Oregon State University nor the names of its contributors
>   may be used to endorse or promote products derived from this software without
>   specific prior written permission.
>
> THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
> ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
> WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
> DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER BE LIABLE FOR ANY DIRECT,
> INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING,
> BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
> DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
> LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE
> OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF
> ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

### DNG built-in lens correction reference

`crates/calibraw-core/src/pipeline/lens_correction/embedded.rs` applies a DNG's
WarpRectilinear opcode with the model of the DNG specification (version 1.4,
chapter 6), checked against how Adobe's DNG SDK 1.4 implements it
(`dng_lens_correction.cpp`). It is an independent implementation; no DNG SDK
source is included.

### Panorama merge design references

These are independent implementations; no source from the projects below is
included.

- `crates/calibraw-core/src/pipeline/panorama/matching.rs` verifies pairs with a
  rotation model when the focal length is known and keeps keypoints spread with a
  bucket sieve, as cpfind of [Hugin](https://hugin.sourceforge.io/)
  (GPL-2.0-or-later) does; `camera.rs` drops correspondences that stay far off
  after bundle adjustment, as Hugin's cpclean does.
- `crates/calibraw-core/src/pipeline/pyramid.rs` masks pyramid filters with an
  image's coverage, and `panorama/seams.rs` starts from each pixel's deepest
  frame, after [Enblend](https://enblend.sourceforge.net/) (GPL-2.0-or-later).

## Bundled data

The Text effect bundles Noto Sans, Noto Serif and Noto Sans Mono under the
SIL Open Font License 1.1. The license and copyright notice are in
`crates/calibraw-core/fonts/OFL.txt` and reproduced in `THIRD_PARTY_LICENSES.md`.
The format fixture `data/formats/edit/lut-and-font.calibraw-edit` carries an
unchanged copy of Noto Sans Mono Regular under the same license.

`data/wb_presets.json` is a compact snapshot derived from darktable's white
balance preset database. It is covered by the darktable GPL-3.0-or-later notice
above. The exact CalibRaw snapshot has SHA-256
`a3cefd7cbd6ff107dc7c28f0b363b673aa4061d37180408d4ee4150ff8af5b0c`.

Release packages include the Lensfun profile database from the pinned Lensfun
commit below. Lensfun licenses its database under
[CC BY-SA 3.0](https://github.com/lensfun/lensfun/blob/52cf1a7b0e82e07e0ecaa3391ee5106a6dd1ee54/data/COPYING.CC_BY-SA_3.0).

## Optional AI models

AI model files are not committed to this repository. CalibRaw downloads them only
after user consent, stores them in its model cache, and verifies their size and
SHA-256 digest before use. Model copyright and license terms remain separate
from CalibRaw's GPL license; users must comply with the model terms for their use.

| Feature | Packaged model artifact | License |
| --- | --- | --- |
| Remove | [Big-LaMa ONNX](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/lama) | Apache-2.0 |
| Remove on desktop | [FLUX.2 Klein 4B with fal’s object removal adapter](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/flux-remove-1), [RapidOne conversion and CalibRaw changes](docs/rework/DENOISE_REMOVE_MODELS.md#flux2-klein-4b-onnx-provenance) | Apache-2.0 |
| Subject selection | [BiRefNet ONNX checkpoint](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/briefnet) | MIT |
| Sky selection | [SkySeg U2Net FP32 ONNX](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/skyseg) | MIT; training image provenance is not published |
| Object selection | [SAM 2.1 Hiera Tiny ONNX encoder and decoder](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/sam2) | Apache-2.0 |
| Object selection, Medium and High quality | [HQ-SAM 2 ONNX encoder and decoder](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/sam2) | Apache-2.0 |
| Object selection, High quality: edge refinement | [CascadePSP ONNX](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/cascadepsp) | MIT |
| Depth masks, fog, Relight and depth effects; sky selection at High quality | [Depth Anything 3 Metric Large ONNX](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/da3) | Apache-2.0 |
| RAW denoise | [Greycard Fast and Best, Bayer and X-Trans](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/d602d7c85d44ec9ac598c9c689b3300fa84243b9/models/greycard) | GPL-3.0-or-later |
| People selection: finding people | [RF-DETR-Seg Medium ONNX](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/rfdetr) | Apache-2.0 |
| People selection: body parts | [Sapiens2 0.4B body-part segmentation ONNX](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models/sapiens2) | [Sapiens2 License](https://github.com/facebookresearch/sapiens2/blob/main/LICENSE.md) |
| Auto white balance (Neutralize) | [CalibRaw Auto White Balance ONNX](https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/9b949809c28dc36572e4c63108bcfe3136415d12/models/autowb) | GPL-3.0-or-later |

The CalibRaw Auto White Balance ONNX model is published under GPL-3.0-or-later.
It adapts Ross Wightman's `timm`
[`convnext_nano.in12k_ft_in1k`](https://huggingface.co/timm/convnext_nano.in12k_ft_in1k/tree/f185680dbe452e7d20db71f4e5020b89fe708945)
checkpoint (Apache-2.0; originally pretrained on ImageNet-12k and fine-tuned on
ImageNet-1k) by attaching a linear-space physics stream, global self-attention
bottleneck, and per-pixel illuminant/uncertainty decoder, then fine-tuning on
the Cube++ dataset (Ershov et al., IEEE Access 2020, Zenodo record 4153431,
CC BY 4.0), the MIT Multi-Illumination dataset (Murmann et al., ICCV 2019,
CC BY 4.0), and curated scenes from the Open Images Dataset V7 (Kuznetsova
et al., IJCV 2020; annotations CC BY 4.0, photographs CC BY 2.0), and
exporting with FP16 weights and FP32 compute.

CalibRaw adapts the variance stabilizer and mosaic packing from
[Jess Olmstead’s Greycard](https://github.com/jessolmstead/greycard/tree/8a40035f71b4e3c5a35f0f4918d3f35c8980f733)
under GPL-3.0-or-later. The [model card](https://huggingface.co/jessolmstead/greycard-denoise/blob/39bced6dec9a9d61ff07b888d55c814fa3cc9064/README.md)
and [weight registry](https://github.com/jessolmstead/greycard/blob/8a40035f71b4e3c5a35f0f4918d3f35c8980f733/crates/greycard-ai/src/registry.rs#L595-L722)
give the same licence for the models. The downloads include the original
FP32 ONNX files, licence, model card and training and export scripts.

The float32 BiRefNet models and the SAM 2.1 Hiera Tiny encoder are the
published ONNX files with constant nodes computed ahead of time by
`packaging/models/fold_graph.py`; their weights are unchanged. The float16
BiRefNet model at 768 pixels is converted from the folded one by
`packaging/models/birefnet_fp16.py`. Big-LaMa is the Carve LaMa-ONNX file with
its batch size fixed at 1 and constant nodes computed ahead of time by
`packaging/models/fold_graph.py`; its weights are unchanged.

The people models are exported by `packaging/models/rfdetr_seg_export.py`
from Roboflow's RF-DETR-Seg Medium COCO checkpoint (`rfdetr` 1.11.2) and by
`packaging/models/sapiens2_seg_export.py` from Meta's
[facebook/sapiens2-seg-0.4b](https://huggingface.co/facebook/sapiens2-seg-0.4b)
(revision `449b3c5335e6722bb94990abdd1aa6e612432f22`); the Sapiens2 export
stores its weights as float16. The Sapiens2 License is not an open-source
license: it grants use, modification and redistribution, requires a copy of
it with every copy of the model (published beside the artifact), and
prohibits uses including surveillance, biometric processing and identifying
people. The download consent names and links it. CalibRaw uses the model only
to mask body parts of the person a mask selects, and finds that person again
by position, never by appearance.

The object-selection models for Medium and High quality are exported by
`packaging/models/sam2_hq_export.py` from SysCV's
[HQ-SAM 2](https://github.com/SysCV/sam-hq) SAM 2.1 Hiera Large checkpoint
([lkeab/hq-sam](https://huggingface.co/lkeab/hq-sam), revision
`09b02a333b37772133eff3997bdba997867374b7`), with wrappers following
[samexporter](https://github.com/vietanhdev/samexporter) (MIT), and by
`packaging/models/cascadepsp_export.py` from the
[CascadePSP](https://github.com/hkchengrex/CascadePSP) release v1.0 model,
Copyright (c) 2020 Ho Kei Cheng, Jihoon Chung.

The scene-depth model is exported by `packaging/models/da3metric_large_export.py`
and `packaging/models/attention_blocks.py` from ByteDance Seed's
[Depth Anything 3](https://github.com/ByteDance-Seed/Depth-Anything-3)
`DA3METRIC-LARGE` checkpoint
([depth-anything/DA3METRIC-LARGE](https://huggingface.co/depth-anything/DA3METRIC-LARGE),
revision `4010e39f3634a45bc60553321fb49fb760bd594e`, Apache-2.0), with large
weights stored as float16 and per-head attention.

The SkySeg model's upstream MIT notice is reproduced here:

> MIT License
>
> Copyright (c) 2021 xiongzhu666
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

## Native libraries and release packages

Depending on the platform, release artifacts link or bundle the following
native components:

- [LibRaw master at a9a14b1](https://github.com/LibRaw/LibRaw/tree/a9a14b1970d188c25dade81f8326ff00a6e33649),
  Copyright LibRaw LLC and other named contributors. LibRaw is dual-licensed
  under LGPL-2.1 and CDDL-1.0; CalibRaw uses the
  [LGPL-2.1 option](https://github.com/LibRaw/LibRaw/blob/a9a14b1970d188c25dade81f8326ff00a6e33649/LICENSE.LGPL).
- [Lensfun master at 52cf1a7](https://github.com/lensfun/lensfun/tree/52cf1a7b0e82e07e0ecaa3391ee5106a6dd1ee54). The library
  is [LGPL-3.0](https://www.gnu.org/licenses/lgpl-3.0.html) and its separately
  packaged profile database is
  [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/legalcode).
- [ONNX Runtime](https://github.com/microsoft/onnxruntime), under the MIT
  license. Desktop Automatic mode downloads a pinned platform archive from
  [CalibRaw Artifacts](https://huggingface.co/Duecki/CalibRaw-Artifacts); Manual
  mode uses the runtime selected by the user. Android ships ONNX Runtime 1.30.0
  built from source with its WebGPU execution provider, which includes
  [Dawn](https://dawn.googlesource.com/dawn) (BSD-3-Clause) and the
  dependencies its pinned release lists; see its
  [license](https://github.com/microsoft/onnxruntime/blob/v1.30.0/LICENSE) and
  [third-party notices](https://github.com/microsoft/onnxruntime/blob/v1.30.0/ThirdPartyNotices.txt).
  Its WebGPU Split kernel carries CalibRaw's patch
  `android/app/src/main/cpp/cmake/onnxruntime-webgpu-split-batches.patch`,
  under the same license.
  The Flatpak also builds ONNX Runtime 1.30.0 from source with this provider,
  unpatched. Its Dawn includes
  [SPIRV-Tools](https://github.com/KhronosGroup/SPIRV-Tools) (Apache-2.0),
  [SPIRV-Headers](https://github.com/KhronosGroup/SPIRV-Headers) (MIT),
  [Vulkan-Headers](https://github.com/KhronosGroup/Vulkan-Headers) and
  [Vulkan-Utility-Libraries](https://github.com/KhronosGroup/Vulkan-Utility-Libraries)
  (Apache-2.0), and the [RenderDoc](https://github.com/baldurk/renderdoc) API
  header (MIT). The package installs their license texts.
- [DirectML](https://github.com/microsoft/DirectML) 1.15.4. The Windows
  Automatic runtime archive includes the redistributable `DirectML.dll` from the
  `Microsoft.AI.DirectML` NuGet package under its
  [license](https://www.nuget.org/packages/Microsoft.AI.DirectML/1.15.4/License).
- The Microsoft Visual C++ runtime (`msvcp140.dll`, `msvcp140_1.dll`,
  `msvcp140_atomic_wait.dll`, `vcruntime140.dll` and, on x86_64,
  `vcruntime140_1.dll`). Windows artifacts include these redistributable files
  from Visual Studio for ONNX Runtime and its WebGPU execution provider,
  under the Visual Studio
  [license terms](https://visualstudio.microsoft.com/license-terms/) for
  [distributable code](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution).
  `BUILD-INFO.txt` records their version.
- [DirectX Shader Compiler](https://github.com/microsoft/DirectXShaderCompiler)
  (`dxcompiler.dll`), under the
  [University of Illinois/NCSA](https://github.com/microsoft/DirectXShaderCompiler/blob/main/LICENSE.TXT)
  and MIT licenses. Windows artifacts include it from the pinned upstream
  release recorded in `BUILD-INFO.txt`, so wgpu compiles shaders for
  Direct3D 12 with DXC; its license texts are in
  `licenses/DirectXShaderCompiler/`.
- Android native builds also statically link pinned GLib (LGPL-2.1-or-later),
  GNU libiconv (LGPL-2.1), PCRE2 (BSD-3-Clause), libffi (MIT), and zlib
  (Zlib). Their versions and source hashes are pinned in
  `android/app/src/main/cpp/CMakeLists.txt` or its resolved GLib subprojects.
- Android packages include the Android NDK's `libc++_shared` runtime, licensed
  under Apache-2.0 with the LLVM exception. The NDK supplies the applicable
  notices in its `NOTICE` and `NOTICE.toolchain` files.
- The committed Gradle wrapper is part of Gradle, licensed under Apache-2.0.

Windows and macOS artifacts may bundle additional runtime libraries discovered
from the build environment. `BUILD-INFO.txt` and `SHA256SUMS.txt` in each
artifact identify the build and bundled binaries. Those libraries retain their
upstream licenses.

## Rust dependencies

CalibRaw uses [Rawler 0.8.0](https://github.com/dnglab/dnglab/tree/0.8.0/rawler)
as the explicit decoder backend for `.dng` files, and its lossless JPEG decoder
for the tiles of Sony lossless compressed `.arw` files. Rawler is Copyright (C) Daniel
Vogelbacher, Pedro Côrte-Real, and contributors, and is licensed under
[LGPL-2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html). Rawler's
JPEG-XL DNG support uses the pure-Rust `jxl-oxide` decoder and does not add a
native JPEG-XL runtime dependency. The complete resolved notices for Rawler and
its dependencies are included in `THIRD_PARTY_LICENSES.md`.
JPEG XL export uses the pure-Rust `zune-jpegxl` encoder, licensed under
MIT OR Apache-2.0 OR Zlib, without a native codec runtime.
Desktop builds read game controllers with
[gilrs 0.11](https://gitlab.com/gilrs-project/gilrs), licensed under
Apache-2.0 OR MIT. It embeds the controller mappings of
[SDL_GameControllerDB](https://github.com/mdqinc/SDL_GameControllerDB),
Copyright (C) 1997-2025 Sam Lantinga, under the zlib license.

Resolved Rust crate names, versions, and checksums are recorded in
`Cargo.lock`. Each crate retains the license declared by its package and source
repository. CalibRaw does not relicense those dependencies. This includes the
bundled egui default fonts (Hack, Noto Emoji, Ubuntu Light, and emoji-icon-font)
and the Phosphor icon font; their MIT, OFL-1.1, Ubuntu Font Licence 1.0, and
other applicable terms are reproduced with the crate notices.

Complete resolved Rust dependency license texts and package attribution are in
the generated `THIRD_PARTY_LICENSES.md` release bundle. Regenerate it from
`Cargo.lock` with `bash scripts/generate_licenses.sh`.

## License policy

Rust dependency licenses are checked in CI against the explicit allow-list in
`deny.toml`. A new proprietary, noncommercial, research-only, or otherwise
unreviewed Rust dependency license fails that check. Native components,
adapted source, bundled data, and optional model licenses require separate
manual review and are recorded above.

The full GPL-3.0 text governing CalibRaw and compatible adaptations is in
[`COPYING`](COPYING).
