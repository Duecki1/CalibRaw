# AI parity goldens

Reference outputs of `crates/calibraw-ai/tests/parity.rs`, from CPU sessions.
`SHA256SUMS` pins every file. Do not edit by hand; bless them again with
`CALIBRAW_PARITY_BLESS=1` (see [AI parity](../../docs/DEVELOPMENT.md#ai-parity)).

| Files | Content |
|---|---|
| `subject-*.png`, `sky.png`, `object*.png`, `people-*.png` | Probability masks, 8-bit grayscale |
| `depth-low*.png`, `depth-medium*.png` | Relative depth with the sky farthest, 8-bit grayscale, and the x and y of the normals predicted with it (MoGe-2 ViT-S for Low, ViT-L for Medium), 8-bit grayscale stored as `round(127 n) + 128` |
| `denoise-bayer.png`, `denoise-best-bayer.png` | Denoised RAW sensor codes, 16-bit grayscale |
| `denoise-xtrans.png`, `denoise-best-xtrans.png` | Camera RGB; 16-bit samples are IEEE float16 bit patterns |
| `remove*` (Big-LaMa, FLUX 512 and FLUX 1024) | The Remove patch as float16 RGB, its alpha, and its position in the crop |

The denoise pairs cover Greycard Fast and Best on 504 × 504 sensor
crops that cross both 480-pixel tile boundaries. Both sensor types run
on the mosaic directly. Only `remove*` depends on GPU rendering before
inference and is specific to the adapter that blessed it.
