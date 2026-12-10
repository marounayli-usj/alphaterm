# Contributing

Thanks for helping with alphaterm. Bug reports, fixes and small features are all welcome.

## Before you start

For a bug fix, open a pull request directly. For a new feature or a large change, open an issue first so we can agree on it before you spend time on code.

alphaterm runs on Linux (Wayland and X11). Windows support is experimental. macOS is not supported.

## Build and test

You need a stable Rust toolchain. On Linux you also need the fontconfig and freetype development packages (`libfontconfig1-dev` and `libfreetype-dev` on Debian and Ubuntu).

```sh
cargo run       # debug build
cargo test
```

The Development section of the README explains how to drive a build with the `test-harness` feature, which can type commands and save a screenshot for you.

## Before you open a pull request

CI runs these checks, so run them first:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Keep each pull request to one change. Say what it fixes or adds, and how you tested it. A screenshot helps for anything you can see on screen.

## License

alphaterm is dual-licensed under MIT and Apache 2.0. By contributing, you agree that your work is released under the same terms.
