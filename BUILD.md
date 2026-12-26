# Building & Testing `hdrmapviewer`

`hdrmapviewer` is written in pure Rust with no C toolchain required for image decoding. It builds as a native desktop application, a headless CLI tool (`hdrinfo`), and a WebAssembly (WASM) web application.

## Prerequisites

- **Rust** (stable toolchain via [rustup](https://rustup.rs/))
- **Linux desktop builds only:** GTK 3 and XKB development headers for the native GUI and file dialogs:
  ```bash
  sudo apt-get install -y libgtk-3-dev libxkbcommon-dev
  ```
- **Web (WASM) builds only:**
  ```bash
  rustup target add wasm32-unknown-unknown
  cargo install trunk
  ```
- **Regenerating derived format samples only:** `ffmpeg` on `PATH` (not needed to build or run the app or tests).

## Desktop Application

Run the GUI in release mode (recommended for fast decoding and analysis of high-resolution images):

```bash
cargo run --release
```

To compile the binary without running it:

```bash
cargo build --release
```

## Headless CLI (`hdrinfo`)

Inspect one or more images without starting the GUI:

```bash
cargo run --release --bin hdrinfo -- samples/ultrahdr/sample_01.jpg
```

Pass `--json` to emit a compact JSON array (one object per file):

```bash
cargo run --release --bin hdrinfo -- --json samples/ultrahdr/sample_01.jpg
```

## Web Application (WASM)

Start a local development server (default: `http://localhost:8080`):

```bash
cd web
trunk serve
```

Build a static production bundle into `web/dist/`:

```bash
cd web
trunk build --release --public-url ./
```

Verify both the library and the web crate compile cleanly for WebAssembly:

```bash
cargo check --target wasm32-unknown-unknown
cargo check --manifest-path web/Cargo.toml --target wasm32-unknown-unknown
```

## Tests & Code Quality

Run the test suite, linter, and formatting checks (matching CI):

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Helper Tools

The repository includes three small maintenance binaries under `tools/`:

- **Generate synthetic Ultra-HDR test JPEGs:**
  ```bash
  cargo run --release --bin make_sample -- <output.jpg> [width] [height] [exif-orientation 1-8] [srgb|p3|adobe|bt2020|romm]
  ```
- **Anonymize source samples and derive AVIF/HEIC/JXL/SDR samples** (requires `ffmpeg`):
  ```bash
  cargo run --bin prepare_samples
  ```
- **Regenerate `licenses.txt`** after adding, removing, or updating dependencies:
  ```bash
  cargo run --bin gen_licenses
  ```
