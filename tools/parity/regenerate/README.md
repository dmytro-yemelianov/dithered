# Regenerating the parity references

`../reference/*.png` were rendered by the Python app's `DitherRenderer` (headless moderngl),
which is not part of this repository, so they can only be regenerated with a copy of that app
(the `modern_dither/` package). From its root, with a Python env that has its dependencies:

1. Decode `assets/lisa.jpg` with the Rust `image` crate (the version in `Cargo.lock`) and
   save it as `<work>/assets/lisa.png`. Both renderers must see identical pixels; PIL and
   zune-jpeg disagree on about 28% of them.
2. Copy `crates/core/data/palettes.json` to `<work>/`. Then, from `<work>`, run
   `python make_cases.py <work>/rs_out`, which writes `cases.json`.
3. Run `python py_ref.py <work>/cases.json <work>/py_out`, then copy `py_out/*.png` to
   `../reference/`.

`make_cases.py` also writes the app script; `../steps.json` is that script, with each
screenshot step turned into an `expect` step. `compare.py` diffs two folders of frames if
you want a report rather than pass/fail.

## Error-diffusion scenes (Rust only)

The last eight scenes in `../steps.json` (`ed_mode10` to `ed_mode16`, one per
error-diffusion mode on the Commodore 64 palette, and `ed_options`: Floyd-Steinberg on white
1-bit with serpentine off and strength 0.5) are not from `make_cases.py`. The Python app had
no error diffusion, so their references in `../reference/ed_*.png` were rendered by this app
on an Apple GPU. They guard against regressions; they are not parity with Python. To
regenerate them after an intended change, write all frames to a scratch folder and copy
only `ed_*.png` back, so the Python references keep their original files:

    DITHERGL_EXPECT_DIR=/tmp/ref DITHERGL_EXPECT_UPDATE=1 DITHERGL_FIXED_TIME=1.5 \
      DITHERGL_SCRIPT=tools/parity/steps.json target/release/dithergl --assets assets --image lisa.jpg
    cp /tmp/ref/ed_*.png tools/parity/reference/

## `glitch_canvas` (differs from Python on purpose)

The Python shader let colour bleeding overwrite chromatic aberration, analog artifacts, chroma
shift and pixel separation. This app fixed that, so `../reference/glitch_canvas.png` is
rendered by this app, like the `ed_*` scenes: after regenerating the Python references, put
this one back.

## llvmpipe references (CI)

`../reference-llvmpipe/` hold the same scenes rendered by this app with Mesa's software
rasteriser under Xvfb, so the CI `render` job catches renderer regressions without a GPU.
They are not Python references: noise-based modes differ from the Apple GPU frames by a
few percent of pixels, because GPUs compute `sin()` differently. To regenerate them, for
example after a Mesa update on the runner or an intended rendering change, run the CI
workflow by hand with `bless` set, then commit the `reference-llvmpipe` artifact into
`../reference-llvmpipe/`:

    gh workflow run ci.yml --ref <branch> -f bless=true
    gh run download <run id> -n reference-llvmpipe -D tools/parity/reference-llvmpipe
