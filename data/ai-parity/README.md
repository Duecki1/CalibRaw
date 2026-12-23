# AI parity goldens

Reference outputs of `crates/calibraw-ai/tests/parity.rs`, from CPU sessions.
`SHA256SUMS` pins every file. Do not edit by hand; bless them again with
`CALIBRAW_PARITY_BLESS=1` (see [AI parity](../../docs/DEVELOPMENT.md#ai-parity)).

| Files | Content |
|---|---|
| `subject-*.png`, `sky.png` (SkySeg), `sky-high*.png` (DA3Metric-Large at 1008 px; `-lake` has false sky to remove), `object*.png`, `people-*.png` | Probability masks, 8-bit grayscale |
| `depth-low*`, `depth-medium*`, `depth-high*` | 16-bit scene disparity, 8-bit sky probability, octahedral `SceneNormals` (`round(127 e) + 128`) and camera from DA3Metric-Large at 504 / 756 / 1008 px |
| `denoise-bayer.png`, `denoise-best-bayer.png` | Denoised RAW sensor codes, 16-bit grayscale |
| `denoise-xtrans.png`, `denoise-best-xtrans.png` | Camera RGB; 16-bit samples are IEEE float16 bit patterns |
| `remove*` (Big-LaMa, FLUX 512 and FLUX 1024) | The Remove patch as float16 RGB, its alpha, and its position in the crop |

The denoise pairs cover Greycard Fast and Best on 504 × 504 sensor
crops that cross both 480-pixel tile boundaries. Both sensor types run
on the mosaic directly. Only `remove*` depends on GPU rendering before
inference and is specific to the adapter that blessed it.
