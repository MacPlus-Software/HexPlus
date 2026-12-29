# Hex Plus

**Hex Plus** is an open-source community fork of [Hex (`anomalyco/hex`)](https://github.com/anomalyco/hex) maintained by MacPlus Software (`com.macplus-software.hexplus`), adding:

- **Universal macOS builds (`arm64` + `x86_64`)** — native Apple Silicon and Intel Mac support (defaults `transcribe.cpp` to CPU on `x86_64`, overridable via `HEX_BACKEND=cpu|cpuaccel|metal`).
- **Built-in [TinyASR (`dkaraush/tinyasr`)](https://github.com/dkaraush/tinyasr) engine & all 38 quantized INT4 language packs (75 languages)** from [`TelegramMessenger/TinyASR`](https://huggingface.co/TelegramMessenger/TinyASR) — tiny ~30–38 MB on-demand downloads, fast multi-threaded CPU inference with punctuation, Silero VAD, `tinylid` language detection, `tinypar` paragraphing, and Hex Vocabulary biasing.
- **Fast first-run default:** models are not bundled inside `Hex Plus.app`; on first run Hex Plus downloads the lightweight TinyASR pack (~38 MB) for your language instead of a 300–800 MB model, while keeping all standard Hex models (Parakeet, Whisper, GigaAM, Cohere, Qwen3-ASR, etc.) available in the picker.
- **Separate identity & update channel:** `com.macplus-software.hexplus`, separate data directory (`~/Library/Application Support/hexplus`), and independent macOS update feed (`https://macplus-software.com/downloads/HexPlus.json`).

## Building from Source (macOS Universal)

Prerequisites: Xcode (macOS 26 SDK), Rust toolchain (`rustup target add aarch64-apple-darwin x86_64-apple-darwin`), `cmake`, `ninja`, `jq`.

```sh
# Universal (arm64 + x86_64), ad-hoc signed (for signing/notarizing on another Mac):
HEX_RELEASE_UNSIGNED=1 ./scripts/build-universal.sh

# Universal (arm64 + x86_64), Developer ID signed:
HEX_TEAM_ID=ZCQ7H77CA9 ./scripts/build-universal.sh

# Package HexPlus.zip + HexPlus.json update manifest:
./scripts/package-release.sh "target/app/Hex Plus.app" ~/Builds/HexPlus
```

## Licensing & Attribution

Because Hex Plus integrates [`dkaraush/tinyasr`](https://github.com/dkaraush/tinyasr) and downloads models from [`TelegramMessenger/TinyASR`](https://huggingface.co/TelegramMessenger/TinyASR), the combined **Hex Plus** distribution is licensed under the **GNU General Public License v3.0 or later (GPL-3.0-or-later)** with the app store additional permission ([`LICENSE`](LICENSE), [`LICENSE-EXCEPTION.md`](LICENSE-EXCEPTION.md)).

Upstream projects and credits:
- **[Hex (`anomalyco/hex`)](https://github.com/anomalyco/hex)** by Anomaly & Kit Langton — MIT License ([`LICENSE-HEX-MIT`](LICENSE-HEX-MIT), [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)).
- **[tinyasr (`dkaraush/tinyasr`)](https://github.com/dkaraush/tinyasr)** and **[`TelegramMessenger/TinyASR`](https://huggingface.co/TelegramMessenger/TinyASR)** — GPL-3.0-or-later + App Store exception (`YODAS v3` CC BY 3.0; `Silero VAD` MIT).
