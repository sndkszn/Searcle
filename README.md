# Searcle: Circle to Search for Windows 10/11 x64

**Idea and author:** [sndkszn](https://github.com/sndkszn). **Code written by:** Claude (AI by Anthropic).

Press a hotkey, circle anything on screen, then search or translate it in a built-in panel, without opening a browser.

**Download:** get the installer from [Releases](https://github.com/sndkszn/searcle/releases/latest). No administrator rights needed. The UI is available in English and Russian.

## Usage
- **Alt+Space** freezes the screen (Shift+Space or Ctrl+Shift+Space can be chosen in settings).
- Circle an area or click a word. Drag across words to select a phrase; Ctrl+click adds a word.
- **Search** looks up the selected text; if the area has no text, it searches by image (Google Lens, or Yandex if selected or if Google refuses).
- **By photo** searches by the image of the area without text recognition.
- **Translate** draws the translation over the original (press again to revert). The lines button opens a panel where you can edit the text (Enter translates again).
- Esc closes the panel or overlay. Tray icon: capture, settings, exit.

## Image search and history
Circling starts an image search right away (can be turned off in settings). The search box adds words to that image. The History tab keeps the last 40 searches on your computer; entries can be deleted.

## Search engines
Google, Yandex, Bing, DuckDuckGo, Brave, Startpage, Ecosia, Yahoo, Qwant, Mojeek, Baidu, Perplexity AI, YouTube, Wikipedia, Reddit and GitHub. Photo search uses Google or Yandex; other engines fall back to Yandex.

## Themes
Settings (gear) → Theme: 10 monochrome themes, black by default.

## Translation and slang
Without a key: Google Translate + Urban Dictionary (for short English phrases).
Better: a free Gemini key (aistudio.google.com/apikey) → Settings → paste → Save.

## Privacy
Text recognition runs locally. What you translate or search is sent to the internet, including the circled image. The API key is stored encrypted (DPAPI).

## Troubleshooting
- Per-app VPN routing: add `msedgewebview2.exe` as well as `Searcle.exe`; the search pages are loaded by WebView2.
- Russian text is not recognized: Windows Settings → Time & language → Language → Russian → "Optical character recognition".
- Alt+Space is taken (PowerToys, Copilot): the app picks another combination and tells you.
- SmartScreen warns about the installer because it is not signed: "More info" → "Run anyway".

## Building
On Windows: `rustup target add x86_64-pc-windows-gnu`, install MinGW-w64, then `cargo build --release --target x86_64-pc-windows-gnu`.
On Linux: `./build.sh` (mingw-w64, NSIS, Rust with the x86_64-pc-windows-gnu target).
