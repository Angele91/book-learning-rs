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

## Kokoro voice and CMU dictionary (downloaded at runtime)

The local voice downloads these into the data folder (`models/kokoro-82m`)
the first time it is needed. They are not part of this repository.

- Kokoro-82M by hexgrad, Apache-2.0: <https://huggingface.co/hexgrad/Kokoro-82M>.
  The app uses the ONNX conversion and its voices from
  <https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX> (Apache-2.0),
  at a fixed revision.
- The CMU Pronouncing Dictionary, Copyright (C) 1993-2015 Carnegie Mellon
  University, BSD-style license:
  <https://github.com/cmusphinx/cmudict/blob/master/LICENSE>. Used to turn
  English text into phonemes.
- Text is turned into phonemes by code in this repository
  (`crates/bl-voice/src/kokoro/`), not by espeak-ng.

## Wikcionario (downloaded at runtime)

The offline dictionary downloads the text of the Spanish Wiktionary into the
data folder and indexes it there. It is not part of this repository.

- Text by the Wikcionario contributors (<https://es.wiktionary.org>),
  CC BY-SA 4.0: <https://creativecommons.org/licenses/by-sa/4.0/>.
- Extracted by wiktextract and published by <https://kaikki.org>. The index
  keeps only headwords, parts of speech, up to three senses and inflected
  forms.

## esaxx-rs (vendored, patched)

`vendor/esaxx-rs` is a copy of esaxx-rs 0.1.10 by Nicolas Patry
(<https://github.com/Narsil/esaxx-rs>), Apache-2.0, its license in that
folder. One change, in `build.rs`, so the app links on Windows:
`vendor/esaxx-rs/README.md`.
