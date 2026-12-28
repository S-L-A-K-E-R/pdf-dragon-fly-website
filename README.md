<img src="crates/app/icon.svg" width="72" alt="">

# PDF Dragonfly

Change anything in a PDF. Click a word and type: the text keeps its own font, spacing and line breaks,
because Dragonfly rewrites the text inside the file instead of covering it up.

**[Open it in your browser](https://s-l-a-k-e-r.github.io/pdf-dragon-fly-website/)** or
**[get the desktop app](https://github.com/s-l-a-k-e-r/pdf-dragon-fly-desktop/releases)**.

Free, open source, and everything happens on your own device. No file is ever uploaded.

![Editing text in place](docs/edit.png)

## What it does

- **Edit the text that is there**, in the font that is there. Paragraphs flow around the change.
- **Letters the font lacks** come from the same font elsewhere in the file, from your own copy, or from
  180 open font families, many made to match commercial ones. Dragonfly names the exact font, so you can
  get a license if you want a perfect match.
- **Find and replace** in the whole document.
- **Add** text, pictures, signatures, highlights, drawings, shapes, page numbers and watermarks, and move
  or remove them later.
- **Pages**: merge, split, reorder, turn, duplicate, delete, extract.
- **Export** to Word, PNG, JPEG, SVG, text, Markdown and HTML.
- **Inspect**: every detail of a PDF with editable fields, fonts, and the personal data it hides, which
  you can take out.
- **Protect** with a password, and make files smaller.
- Several PDFs at once, undo for everything, light and dark, computer and phone. Press `Ctrl K` for all
  tools.

The [desktop app](https://github.com/s-l-a-k-e-r/pdf-dragon-fly-desktop) is the same program with file
dialogs and the fonts installed on your computer.

## Not yet

Text in scans (it is only a picture there), filling in form fields, and right-to-left or vertical text.
A file that opens with a password keeps it, and limits set by the author are respected.

## Build it

You need [Rust](https://rustup.rs) and [Trunk](https://trunkrs.dev) (`cargo install trunk`).

```sh
rustup target add wasm32-unknown-unknown
cargo run --release -p font-library -- fetch web/fonts   # once, about 130 MB
cd web && trunk serve --open
```

`cargo test` runs the tests. To check many files at once, run
`cargo run --release -p dragonfly-engine --example corpus FILES`.

| Where | What |
| --- | --- |
| `crates/dragonfly-engine` | Everything about PDFs. Pure Rust, no interface. |
| `crates/app` | The interface ([Leptos](https://leptos.dev)), shared with the desktop app. |
| `crates/font-library` | Collects the fonts and checks them against a fixed list. |
| `web` | The website. |

## License

[MIT-0](LICENSE): do what you like, no credit needed. Libraries are MIT, Apache-2.0 or similarly open. The
fonts keep their own open licenses, listed in `fonts/LICENSES.txt` of a build.
