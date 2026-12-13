# Third-party assets

The code in this repository is licensed under `MIT OR Apache-2.0` (see
`LICENSE-MIT` and `LICENSE-APACHE`). The assets below are not covered by that
license; each keeps its own terms.

## Fonts

`crates/bl-app/assets/fonts/AtkinsonHyperlegible-*.ttf`

- Atkinson Hyperlegible, Copyright 2020 Braille Institute of America, Inc.
- Source: <https://github.com/googlefonts/atkinson-hyperlegible>
- License: SIL Open Font License 1.1, in
  `crates/bl-app/assets/fonts/LICENSE-Atkinson-Hyperlegible.txt`.
- The TTFs were converted from the WOFF2 files (latin and latin-ext subsets)
  with `crates/bl-app/examples/convert_fonts.rs`. The OFL allows this; the
  fonts keep their reserved name and license.

## Sounds

`assets/sounds/*.wav`: `cards-pack-open-1`, `coin-collect`, `error-buzz`,
`hover-tick`, `power-up-7`, `success-chime`, `switch-on`.

- By Kenney (<https://kenney.nl>), CC0 1.0 (public domain), taken from the
  soundcn registry (<https://github.com/kapishdima/soundcn>), which lists
  each sound's author and license. `cards-pack-open-1` was converted from MP3
  to WAV.

## GLiNER model (downloaded at runtime)

The entities feature downloads the model `knowledgator/gliner-x-base` into the
data folder the first time it runs. It is not part of this repository.

- Model page and license: <https://huggingface.co/knowledgator/gliner-x-base>
  (Apache-2.0 according to its model card).
