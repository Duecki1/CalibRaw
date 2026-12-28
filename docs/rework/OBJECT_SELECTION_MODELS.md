# Object selection: model evaluation

Status: implemented, December 2026, as the Object mask quality setting
(see [Implementation](#implementation)).

**Decision:** three quality levels.

| Level | Pipeline | Extra download | Runs on |
|---|---|---|---|
| Low | SAM 2.1 tiny (today's, unchanged) | — | everywhere |
| Medium | HQ-SAM 2 | 870 MB | desktop and Android |
| High | HQ-SAM 2 + CascadePSP edge refinement | 870 MB + 271 MB | desktop, best with a GPU |

- **Medium:** HQ-SAM 2 selects the right object much more often (63% of test
  images above IoU 0.8 against 36% for tiny), and its edges are better.
- **High:** CascadePSP sharpens HQ-SAM 2's edges on 420 of 470 test images
  and makes 3 worse. It never broke up thin structures on the Demo photos.
- **Ruled out:**
  - small, base+ and large are no better than tiny;
  - BiRefNet as a refiner, in its tested form, broke thin structures apart
    and added background slivers.

## Question

Object selection (mask Object components, Refine Object areas, Remove Object
parts) runs SAM 2.1 Hiera tiny, and its edges are soft. Would a better
GPL-compatible model fix that, either as a replacement or as a "Medium"
quality?

## Why edges are soft today

`infer_object_mask` (`crates/calibraw-ai/src/models/object.rs`) does this:

1. **Source.** The source is at most 4096 px on the long edge and 12 MP
   (`ai_mask_source_proxy_edge`). On constrained-memory devices it is the
   preview.
2. **Crop.** The crop is a square around the painted area: the larger of the
   padded paint box, 16% of the short side and 96 px, times 1.5. It grows to
   ×2.3 and then to the full frame when the mask touches the crop border.
3. **Encoder.** The crop is scaled to 1024².
4. **Decoder.** The decoder returns **256×256 logits over the crop**. Checked
   in the ONNX graph: a 64² embedding, two ×2 ConvTranspose layers and no
   Resize. Edge refine runs at 256² against a downscaled guide. The result is
   then scaled bilinearly up to the crop.

A mask pixel therefore covers 2.6 proxy pixels for a small object and 8–15 for
a large one. **Every SAM-family model has the same 256² decoder output**,
HQ-SAM 2 included. A different model changes which object is found and how
well its outline is placed, but sub-pixel edge detail needs a refinement pass
at the crop's own resolution.

## Candidates and licenses

CalibRaw is GPL-3.0-or-later, so weights must be under Apache-2.0, MIT, BSD or
a similar license.

| Candidate | Weights license | Status |
|---|---|---|
| SAM 2.1 tiny / small / base+ / large | Apache-2.0 | Tested |
| HQ-SAM 2 (`sam2.1_hq_hiera_large`, beta, large only) | Apache-2.0 (SysCV/sam-hq) | Tested |
| CascadePSP (mask refiner, ResNet-50 PSPNet) | MIT | Tested as a refiner |
| BiRefNet General-Lite on the object crop (already shipped) | MIT | Tested as a refiner |
| Guided filter at full resolution (`mask_refine::guided_filter_color`) | — | Tested as a refiner (first run only) |
| HQ-SAM v1, Light HQ-SAM, EfficientViT-SAM, MobileSAM, EfficientSAM, EdgeTAM | Apache-2.0 | Not tested: SAM-1 decoders with the same 256² output, aimed at speed |
| SegRefiner | Apache-2.0 | Not tested: diffusion refiner, too slow |
| SAM 3 | Meta "SAM License": bans military, ITAR and other uses | **Excluded**: field-of-use restrictions conflict with GPL-3.0 |
| ZIM (promptable matting) | CC BY-NC 4.0 | **Excluded** |

## Method

- **Dataset.** DIS5K validation (DIS-VD): 470 photos of 1–6K with
  pixel-accurate masks of hard objects such as bags, bikes, chairs, glasses
  and fences. Its terms allow research use. It was used only for local
  evaluation and nothing from it ships.
- **Pipeline.** A Python port of the app's pipeline:
  - the source limit;
  - prompt sampling (16 foreground, 6 background, box corners, guard
    points);
  - crop expansion;
  - candidate scoring;
  - connected-component and hole cleanup;
  - edge refine at 0.55.
  Each SAM variant plugs in as encoder and decoder. This is a port, not the
  app itself: numbers are comparable to each other, not to the app's exact
  output.
- **Painting.** The simulated user paints over the whole object, as the tool
  expects:
  - back-and-forth passes 1.5 brush radii apart across the object's box;
  - one point every 0.75 radii (the app's stroke spacing);
  - points kept where the brush centre is on the object;
  - the default brush (radius 0.055 of the short side), smaller for thin
    objects.
  A first run used a single zigzag line across the object instead. That gave
  SAM a narrow box, made every model pick parts, and was discarded.
- **Metrics,** at proxy resolution:
  - mask IoU;
  - the share of images above IoU 0.8;
  - boundary IoU in bands of 0.5% and 0.2% of the diagonal (BIoU.5,
    BIoU.2; BIoU.2 is the fine-edge measure);
  - mean absolute error in the boundary band (band MAE: lower is better,
    and it captures soft-edge quality).
- **Real photos.** Six cases on four Demo photos, each painted over the whole
  object and checked by eye:
  - the AI-parity ship's hull;
  - the whole ship, masts included;
  - two shinkansen;
  - two plush figures.

## Results (DIS-VD, 470 images, whole-object painting)

| Variant | mIoU | IoU > 0.8 | BIoU.5 | BIoU.2 | band MAE | Better / same / worse than tiny (IoU ±0.01) |
|---|---|---|---|---|---|---|
| tiny (today) | 0.692 | 36% | 0.382 | 0.228 | 0.339 | — |
| small | 0.637 | 28% | 0.337 | 0.195 | 0.371 | 156 / 60 / 254 |
| base+ | 0.588 | 20% | 0.325 | 0.191 | 0.364 | 109 / 49 / 312 |
| large | 0.698 | 39% | 0.387 | 0.230 | 0.322 | 201 / 68 / 201 |
| **HQ-SAM 2** | **0.794** | **63%** | **0.503** | **0.319** | **0.239** | 353 / 73 / 44 |
| tiny + BiRefNet crop | 0.711 | 45% | 0.437 | 0.308 | 0.271 | 214 / 246 / 10 |
| tiny + CascadePSP (fast) | 0.719 | 43% | 0.457 | 0.328 | 0.234 | 344 / 120 / 6 |
| HQ-SAM 2 + BiRefNet crop | 0.804 | 67% | 0.542 | 0.397 | 0.199 | 388 / 41 / 41 |
| HQ-SAM 2 + CascadePSP (fast) | 0.807 | 66% | 0.551 | 0.399 | 0.187 | 384 / 56 / 30 |

The next table covers only the 170 images that tiny already selects well (IoU
> 0.8), so it isolates edge quality:

| Variant | IoU | BIoU.2 | band MAE |
|---|---|---|---|
| tiny | 0.884 | 0.323 | 0.274 |
| HQ-SAM 2 | 0.916 | 0.392 | 0.176 |
| tiny + BiRefNet crop | 0.909 | 0.465 | 0.151 |
| tiny + CascadePSP (fast) | 0.905 | 0.441 | 0.145 |
| HQ-SAM 2 + CascadePSP (fast) | 0.926 | 0.479 | 0.124 |

How BiRefNet-on-crop works: it runs on the selected mask's bounding box plus
15% and replaces SAM's mask only in a band three SAM mask pixels wide around
SAM's edge. When its own object overlaps SAM's by less than IoU 0.7, it keeps
SAM's mask. It changed 245 of the 470 images.

### HQ-SAM 2 with each refiner

| Variant | mIoU | IoU > 0.8 | BIoU.5 | BIoU.2 | band MAE |
|---|---|---|---|---|---|
| HQ-SAM 2 | 0.794 | 63% | 0.503 | 0.319 | 0.239 |
| HQ-SAM 2 + BiRefNet crop | 0.804 | 67% | 0.542 | 0.397 | 0.199 |
| HQ-SAM 2 + CascadePSP (fast) | 0.807 | 66% | 0.551 | 0.399 | 0.187 |

Images better / same / worse than HQ-SAM 2 alone:

| Variant | IoU (±0.01) | BIoU.2 (±0.02) | band MAE (±0.02) |
|---|---|---|---|
| + BiRefNet crop | 191 / 236 / **43** | 294 / 169 / 7 | 288 / 177 / 5 |
| + CascadePSP (fast) | 222 / 239 / **9** | 420 / 47 / 3 | 432 / 38 / 0 |

### Demo photos

| Case | Observations |
|---|---|
| Whole ship | HQ-SAM 2 is clearly best: whole hull, masts and yards. Tiny misses the dark lower hull and fills the rigging between masts. Base+ adds a false sail. On the masts, HQ-SAM 2 + CascadePSP is thinnest and cleanest; HQ-SAM 2 + BiRefNet breaks them into dashes and specks along the rigging. |
| Ship hull | All are usable. HQ-SAM 2 is cleanest. Tiny, with or without BiRefNet, keeps a rigging blob above the deck. |
| Green shinkansen | HQ-SAM 2 finds the whole nose but takes a balcony patch. BiRefNet removes the patch; CascadePSP keeps it. Tiny adds a patch of building and misses the bottom of the nose. Base+ breaks. |
| White shinkansen | All are good. HQ-SAM 2 also covers the rear cars. |
| Plush, backlit | Tiny and HQ-SAM 2 are good. At the base in the grass, CascadePSP gives the tightest clean edge; BiRefNet adds spiky slivers along the grass blades. Base+ breaks. |
| Figure in flowers | HQ-SAM 2 also takes the blurred foreground flowers. The ears are equally good in all three HQ-SAM 2 variants. |

### Cost

Encoder sizes are fp32 ONNX files exported with the same inputs and outputs as
the shipped encoder; the tiny export matches the shipped file within 1 KB. CPU
times use ONNX Runtime on this machine's 16-core desktop CPU. GPU times come
from PyTorch on an RTX 4070 Ti while other runs shared the GPU, so they are
rough.

| Part | Download | CPU, 8 threads | CPU, 4 threads | GPU |
|---|---|---|---|---|
| tiny encoder | 109 MB (shipped) | 0.74 s | 1.03 s | ~40–70 ms |
| base+ encoder | 277 MB | 1.80 s | — | ~90 ms |
| large / HQ-SAM 2 encoder | 852 MB, plus a ~17 MB HQ decoder | 3.79 s | 5.80 s | ~140–180 ms |
| BiRefNet-Lite, one 1024² pass | 224 MB (shipped for Subject) | 2.90 s | 4.17 s | ~190 ms |
| CascadePSP fast, 1400 px crop | 271 MB | 14.0 s (PyTorch) | 21.1 s | ~330 ms |

These GPU figures do not include memory. On WebGPU, measured later as the
device's used memory above idle, the HQ-SAM 2 encoder peaked at 3.9 GB and
CascadePSP at 6.5 GB for a 720 x 720 input (Implementation). Tiny's peak is
2.1 GB (`SAM_ENCODER` in the registry). An fp16 encoder would roughly halve
the download, but it was not tested.

## Findings

1. **HQ-SAM 2 is the better model.** It does better on the test set (+0.10
   mean IoU; 63% of images above IoU 0.8 against 36%) and on the Demo
   photos: the whole ship with its masts, and the whole green train. Its only
   visible miss was the blurred foreground flowers in front of the figure.
2. **HQ-SAM 2's gain comes entirely from its decoder.** Its image-encoder
   weights are identical to SAM 2.1 large's, and plain large is no better
   than tiny. It adds 13 decoder tensors (+0.18 M parameters) and changes only
   the video-memory modules. Its decoder takes the same inputs as the shipped
   one, so the app's encoder/decoder split and decoder-only reruns would still
   work. The HQ token was trained against large's features, so it cannot be
   put on tiny's encoder.
3. **Small and base+ are worse than tiny** in the app's pipeline (312 images
   worse for base+). On the Demo photos base+ broke apart on the plush and the
   green train. The candidate scoring and cleanup were probably tuned on tiny,
   so these models aren't drop-in replacements. Not investigated further.
4. **CascadePSP is the reliable refiner.**
   - It improves HQ-SAM 2's fine edges on 420 of 470 images and worsens 3;
     its IoU is lower on only 9.
   - It refines only the edge it's given, so it keeps a wrong selection (the
     balcony on the green train) but never breaks thin structures.
   - Its fast mode is one forward pass at 900 px on the crop's long side, so
     its edge has 900 px across the crop, against SAM's 256.
5. **BiRefNet, as tested, isn't a safe refiner.**
   - It makes its own guess at the object. That can remove a wrong area (the
     balcony), but it follows thin texture into the background: the ship's
     rigging broke into fragments, and the plush gained grass slivers.
   - It lowered IoU on 43 images. The fusion would need fragment removal and
     a narrower band before it could be reconsidered.
6. **Domain caveat.** HQ-SAM's training set (HQSeg-44K) includes DIS5K's
   training split, as does BiRefNet's, so their test-set numbers are
   favoured. CascadePSP was trained only on saliency and few-shot datasets.
   The Demo photos, which none of them have seen, support the ranking, but
   six cases are a small sample.

## Decision

1. **Low:** SAM 2.1 tiny, unchanged and bit-identical. It is the only level
   on iOS, where Medium has not been checked.
2. **Medium (desktop and Android):** HQ-SAM 2: the large encoder plus the
   HQ decoder in place of tiny's. It needs no refiner.
   - Cost: an 870 MB download (less in fp16, untested), and about 4 s on an
     8-thread CPU or 0.15 s on GPU for each encoder run. Decoder-only reruns
     after more painting stay cheap.
3. **High (desktop with a GPU):** HQ-SAM 2, then CascadePSP's fast step on
   the selected mask's bounding box plus 15%.
   - CascadePSP takes the binarized mask and the crop, and returns the
     refined alpha at the crop's size.
   - Cost: another 271 MB and about 0.33 s on GPU. On CPU it takes 14–21 s;
     High is still offered there, and its setting says it is meant for
     computers with a dedicated GPU.
4. **Not adopted:**
   - small, base+ and large;
   - BiRefNet as a refiner (finding 5);
   - a second SAM pass on a tighter crop. It wasn't tested; it doesn't change
     the 256² output, and its gain is limited to objects much smaller than
     the first crop.
5. **Remove uses the setting too** (changed 2026-12-28). It first kept Low,
   because its area was dilated by 1–12 px anyway. Since 2026-12-14 the
   dilation only hides pixels from the fill model
   (`RemoveMask::inference_context`), and the fill replaces the selected
   object and its fringe, 0.25% of the photo's shorter edge. An outline that
   misses the object by more than that shows in the result.

### Implementation

- **Setting.** Object mask quality is an app-level performance setting, like
  the Subject, People and Scene depth qualities (`ObjectMaskQuality`,
  serialized `low`, `medium`, `high`). Settings and the setup's AI quality
  step offer it everywhere except iOS, which has Low only. Android offers
  Low and Medium; High needs standard memory. Both rate each quality for
  the device and setup preselects the recommended one
  ([AI quality ratings](../DEVELOPMENT.md#ai-quality-ratings)).
  Masks, the subject refinement and Remove all use it
  (`CalibRawApp::object_models`). It is not stored per selection: a selection
  made again, for example after the image changed, uses the current setting,
  as Subject masks do.
- **HQ-SAM 2** (`packaging/models/sam2_hq_export.py`): the encoder and the
  HQ decoder take and return what the Tiny files do, so prompts, candidate
  scoring, cleanup and decoder-only reruns are unchanged. The cache of
  encoder features records its quality and is not reused across qualities.
  Checked against PyTorch and HQ-SAM 2's predictor: every mask pixel agrees.
- **CascadePSP** (`packaging/models/cascadepsp_export.py`): exported as one
  pass that the app runs three times, because the whole network as one graph
  kept every pass's WebGPU buffers (7.4 GB above idle at 720). Its pyramid
  pooling is written as block means, so the input may be any multiple of 48.
  Its first convolution is split into one over the image and one over the
  masks: over all six channels the WebGPU plugin provider applied the wrong
  weights, and the result looked like an edge map.
- **CascadePSP's input size.** Even one pass needs a lot of WebGPU memory,
  and the need grows with the input's pixels: 4.4 GB above idle at
  576 x 576 and at 912 x 384, 6.5 GB at 720 x 720, and 816 x 816 ran out of
  10.4 GB free. So the app scales the crop's long side to the largest
  multiple of 48 up to 912 at which the padded input has at most 720 x 720
  pixels: a square crop gets 720, a crop twice as wide as tall 912. The size
  is the same on the GPU and the CPU, so both give the same mask; the GPU
  needs about 6.6 GB free, or the step runs on the CPU: 10.3 s at 720 x 720
  and 7.2 s at 912 x 384 on 8 threads of the machine above (ONNX Runtime). On DIS-VD with HQ-SAM 2, a long side of 912 reached mIoU 0.808
  and BIoU 0.407, 720 reached 0.806 and 0.389.
- **Parity.** `object` stays bit-identical; `object_quality` covers Medium
  and High (`data/ai-parity/object-medium.png`, `object-high.png`).

## Reproducing

The harness was outside the repository, in a temporary session folder, and is
gone once that folder is cleared:

- `common.py`: the pipeline port, painting simulation and metrics;
- `run_sam.py`: SAM variants;
- `refine.py`: refiners;
- `demo.py`: the Demo photo cases;
- `export_enc.py`: ONNX encoder export;
- `time_onnx.py`: CPU timing.

Rebuild it from this description, or keep a copy outside the repository; the
project rules forbid adding test harnesses to the codebase.

## Sources

- SAM 2 / 2.1 weights (Apache-2.0): https://github.com/facebookresearch/sam2
- HQ-SAM 2 (Apache-2.0): https://github.com/SysCV/sam-hq/tree/main/sam-hq2
- HQ-SAM paper: https://arxiv.org/abs/2306.01567
- SAM 3 license: https://huggingface.co/facebook/sam3/blob/main/LICENSE
- ZIM license (CC BY-NC 4.0): https://github.com/naver-ai/ZIM
- CascadePSP (MIT): https://github.com/hkchengrex/CascadePSP
- BiRefNet (MIT): https://github.com/ZhengPeng7/BiRefNet
- DIS5K mirror: https://huggingface.co/datasets/nobg/DIS5K
