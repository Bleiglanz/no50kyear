# Third-party files embedded in the binary

Rules: `docs/adr/0010-licensing.md` §3. One line per file; the licence text sits next to the file.

| File | Name and version | Licence | Source | SHA-256 |
|---|---|---|---|---|
| `htmx.min.js` | htmx 2.0.11 | 0BSD (`htmx.LICENSE`) | https://unpkg.com/htmx.org@2.0.11/dist/htmx.min.js | `d6fdc75f204e6bdefa99b69bf1e6d4ac69b8a364f77929f45c13476b4000f717` |
| `sortable.min.js` | SortableJS 1.15.6 | MIT (`sortable.LICENSE`) | https://unpkg.com/sortablejs@1.15.6/Sortable.min.js | `6d0a831fc19b4bae851797ad3393157e861afb7862459c11226359b27e2c4337` |
| `leaflet.js` | Leaflet 1.9.4 | BSD-2-Clause (`leaflet.LICENSE`) | https://unpkg.com/leaflet@1.9.4/dist/leaflet.js | `db49d009c841f5ca34a888c96511ae936fd9f5533e90d8b2c4d57596f4e5641a` |
| `codemirror.js` | CodeMirror 6 (codemirror 6.0.2, @codemirror/view 6.44.2, state 6.7.6, language 6.13.1, commands 6.11.2, search 6.7.3, autocomplete 6.20.4, lint 6.9.8, lang-javascript 6.2.5, with the @lezer parsers, style-mod, w3c-keyname and crelt they bring), bundled into one ES module by `scripts/vendor-editor.sh` | MIT (`codemirror.LICENSE`; the packages it brings are MIT too) | npm, the versions named | `3b7e52eb7d9b0d774e5ccd9c5366d74bfd0e13a45cfe9222c7d753915cca6311` |
| `typescript.js` | TypeScript 6.0.3, `lib/typescript.js` minified by `scripts/vendor-editor.sh` | Apache-2.0 (`typescript.LICENSE`, notices in `typescript.NOTICE`) | npm `typescript@6.0.3` | `74a3c5a90b03e76676227b9452e41e9f61aaf5aabe8ef27220c7ff219aeaee57` |
| `typescript-lib.txt` | TypeScript 6.0.3, the declarations of ES2023, the DOM and DOM iterables (`lib/lib.*.d.ts`) in one file, made by `scripts/vendor-editor.sh` | Apache-2.0 (`typescript.LICENSE`) | npm `typescript@6.0.3` | `bc83cf455b73879153bd18d4055b1e8fb31177016958d495be207430354dc8e6` |
| `leaflet.css` | Leaflet 1.9.4 | BSD-2-Clause (`leaflet.LICENSE`) | https://unpkg.com/leaflet@1.9.4/dist/leaflet.css | `a7837102824184820dfa198d1ebcd109ff6d0ff9a2672a074b9a1b4d147d04c6` |

## Fonts (`assets/fonts`), embedded by `no50kyear-pdf` for print layouts (plan 3.7)

Data, not code: allowed by the owner on 2026-11-26 (SIL Open Font License 1.1, which permits embedding in software and in documents). Not served to browsers.

| File | Name and version | Licence | Source | SHA-256 |
|---|---|---|---|---|
| `NotoSans-Regular.ttf` | Noto Sans (unhinted, static) | OFL-1.1 (`NotoSans.LICENSE`) | https://notofonts.github.io/latin-greek-cyrillic/fonts/NotoSans/unhinted/ttf/NotoSans-Regular.ttf | `dc67b5987378d6523e99db2a633a39f318610855da2966ea698cccb70a0dddc8` |
| `NotoSans-Bold.ttf` | Noto Sans | OFL-1.1 (`NotoSans.LICENSE`) | same place, `NotoSans-Bold.ttf` | `ec874c2dae808ea0095e967f2a785ca8c6cd06bdeb25eb3851b77e75e298d721` |
| `NotoSans-Italic.ttf` | Noto Sans | OFL-1.1 (`NotoSans.LICENSE`) | same place, `NotoSans-Italic.ttf` | `4556c8363f1e5a97be42fec21544b2ff9656314a537f894af9e321dd337bbe87` |
| `NotoSans-BoldItalic.ttf` | Noto Sans | OFL-1.1 (`NotoSans.LICENSE`) | same place, `NotoSans-BoldItalic.ttf` | `c0d10415cd8bf49325678b0bd0b5935613c259bed7c324bafe4427daed707916` |
| `LibertinusSerif-Regular.otf` | Libertinus Serif, as in typst-assets 0.15.1 | OFL-1.1 (`LibertinusSerif.LICENSE`) | crate `typst-assets` 0.15.1, `files/fonts/` | `fcf06307a77367394fcb0ccb241e59eea70dba3d732be309647611224679c733` |
| `LibertinusSerif-Bold.otf` | Libertinus Serif | OFL-1.1 (`LibertinusSerif.LICENSE`) | same | `0264914210ed51b3231ebc92ce529e9f2e166ba9eebf0cd4a579558690a27b64` |
| `LibertinusSerif-Italic.otf` | Libertinus Serif | OFL-1.1 (`LibertinusSerif.LICENSE`) | same | `9a393d63d6e05f620d3dc0190dfd35a8ede58c0808cf0fc9de7fcb9c723e4c24` |
| `LibertinusSerif-BoldItalic.otf` | Libertinus Serif | OFL-1.1 (`LibertinusSerif.LICENSE`) | same | `47a665259f09f554f5d133d7718cdad43ff462c6a6b2328f38023465e62d57ce` |
