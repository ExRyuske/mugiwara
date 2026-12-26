# strawhat

Universal lightweight pure-Rust Wayland desktop shell daemon and CLI — evolving from a multi-compositor UX layer into the core shell of a custom Linux desktop environment.

[Русский](README.ru.md)

## Install

From GitHub Releases (one command):

```bash
curl -fsSL https://raw.githubusercontent.com/ExRyuske/strawhat/main/install.sh | bash
```

[install.sh](install.sh) automatically:
1. Installs the binary to `~/.local/bin/strawhat` (reuses a fresh local build or adjacent binary, otherwise downloads `strawhat-linux-<arch>.tar.gz` with SHA-256 verification; pass `--from-source` to force `cargo build --release`).
2. Downloads multilingual **PP-OCRv5** neural OCR models (`eslav`, `latin`, `cjk`) to `~/.local/share/strawhat/ocr/`.
3. On **Hyprland** in `floating` mode, compiles the patched **hyprbars** plugin to `~/.local/lib/strawhat/hyprbars.so` (vector Cairo `− □ ×` buttons, exact `%WIN%` targeting, `DragController` live Aero Snap preview, fullscreen drag/resize protection, stuck-click release fix, floating-over-fullscreen bar input fix for Citrix/wfica, smart cursor-relative placement for undocked/child floating panels like OBS, and focus refresh on fullscreen/floating transitions) and disables `suppress-maximize-events` in `windowrules.lua` (with backup).
4. Runs `strawhat setup --apply`, reloads the compositor, and restarts the daemon.

Options: `--mode floating|tiling`, `--compositor NAME`, `--ocr-all` (adds `korean`), `--no-ocr-models`, `--no-hyprbars`, `--from-source`, `--uninstall`. Override the GitHub repo via `STRAWHAT_REPO` (default: `ExRyuske/strawhat`).

Uninstall (restores config backups):

```bash
curl -fsSL https://raw.githubusercontent.com/ExRyuske/strawhat/main/install.sh | bash -s -- --uninstall
```

## Architecture

- **Zero extra UI dependencies**: pure-Rust core using **`tiny-skia`** + **`fontdue`** with no GTK, Qt, Slint, `libfontconfig`, `libwayland-client`, `libxkbcommon`, GPU drivers, or `libonnxruntime`.
- **Unified `tiny-skia` rendering**: all overlays (**Overview**, **Dock**, **Window Switcher**, **Settings**, **AI Assistant** bar/overlay, **Screenshot** annotations) render directly to Wayland SHM buffers over `wlr-layer-shell` with zero GPU overhead. All surfaces follow system theme and accent colors (`GTK4`/`GTK3` CSS including Noctalia/Matugen/Pywal `@import`s, KDE `kdeglobals`, and GNOME `gsettings`) with **EN / RU / Auto** i18n.
- **Zero idle overhead**: when overlays and the AI HUD are closed and the dock is auto-hidden, overlay surfaces are destroyed and the event loop sleeps indefinitely in `poll()` (reactive `eventfd` wakeup for AI/voice). Heavy models (`PP-OCRv5`, `GigaAM v4`) and video wallpapers run in isolated worker processes so daemon RAM stays lean.
- **Standard Wayland protocols**: `zwlr_layer_shell_v1`, `ext_image_copy_capture_v1` (fallback: `zwlr_screencopy_manager_v1`), `ext_foreign_toplevel_list_v1` / `zwlr_foreign_toplevel_manager_v1`, `ext_data_control_v1` (fallback: `zwlr_data_control_v1` and `wl-copy`), `ext_workspace_manager_v1`, `wp_cursor_shape_v1`, `wp_fractional_scale_v1`, `wp_viewporter`, `zwlr_virtual_pointer_manager_v1`, `zwp_virtual_keyboard_manager_v1`.

## Features

1. **GNOME-style Overview, App Grid, Search & Dock (`SUPER`)**
   - `SUPER` tap cycle: **1st tap** -> multi-workspace Overview with live window previews & drag-and-drop across workspaces; **2nd tap** -> full installed `.desktop` App Grid with 2D arrow navigation (`←/→/↑/↓/PageUp/PageDown/Home/End`); **3rd tap** -> back to desktop.
   - Clicking the 9-dot dock button opens App Grid directly, and clicking it again returns straight to desktop.
   - Right-click any app tile to pin/unpin or hide it into the **`Скрытые` / Hidden** folder; clicking empty space closes only the open folder first.
   - Typing anywhere in Overview or App Grid searches open windows and installed apps simultaneously (Latin & Cyrillic, `Ctrl+A` layout-independent).
   - Shared bottom Dock with drag-and-drop reordering, auto-hide (`exclusive_zone = 0`), hide on window drag, and destruction in fullscreen for unobstructed VRR / direct scanout.
2. **Window Switchers (`ALT + Tab` & `SUPER + ~`)**
   - `ALT + Tab` / `ALT + Shift + Tab`: Windows-style visual switcher with tight spacing and per-card close button (`×`).
   - `SUPER + ~` / `SUPER + Shift + ~` (bound via physical `code:49`, works on both EN `~` and RU `Ё`): cycles windows belonging only to the currently active application, showing count badge (`App (1/3)`).
3. **Stable Floating & Windowed Management (`--mode floating`)**
   - New non-empty-class windows open floating (`match: class = "^.+$"`), preserving `fix-xwayland-drags`.
   - Windowed/tiling mode cleanly restores `follow_mouse = 1`, `float_switch_override_focus = 1`, and `mouse_refocus = true` so switching modes never breaks window clicks.
   - Protocol-native CSD/SSD detection: **`− □ ×` buttons are shown via `xdg-decoration-unstable-v1` (Wayland) and `_MOTIF_WM_HINTS` (XWayland)** with no hardcoded app list (optional manual overrides in `csd_skip_classes`).
   - **Fullscreen & floating safety**: `SUPER + LMB/RMB` drag/resize ignored on fullscreen windows, fullscreen state is preserved when minimizing/restoring (e.g., Citrix/wfica), `on_focus_under_fullscreen = 1` prevents background clicks from pulling fullscreen apps out, and `cursor:no_warps = true` keeps your mouse from teleporting on minimize.
   - Smart cursor-relative placement for child/undocked floating panels (e.g., OBS detached docks) instead of snapping far away to screen center.
   - `SUPER + Left / Right / Up / Down` Aero Snap, maximize/restore, minimize; live Aero Snap preview on drag.
4. **Wallpaper Engine Compatibility Bridge (`linux-wallpaperengine`)**
   - All Wallpaper Engine rendering (`Scene`, `Video`, `Web`, `Image`) runs exclusively via **`linux-wallpaperengine`** (install with `strawhat wallpaper install-engine`), passing `--assets-dir`, `--fps`, `--volume`/`--silent`, `--scaling`, `--no-fullscreen-pause`, `--set-property`, and per-monitor `--screen-root`.
   - **Steam Wallpaper Engine `config.json` bridge**: detects Steam libraries, parses `config.json` with Proton path translation (`Z:\`, `C:\`), reads `project.json` metadata, launches the official Steam Wallpaper Engine UI (`strawhat wallpaper ui`), and optionally live-syncs changes (`sync_steam_ui`).
5. **OpenCode-Backed AI Assistant (Thin Desktop Overlay + MCP Server + GigaAM v4 Voice)**
   - **Zero-lag click-through overlay** (`strawhat-ai-overlay`, empty `wl_region`, `KeyboardInteractivity::None`) destroyed completely when idle.
   - **OpenCode backend (`opencode run --format json`)**: `strawhat` acts purely as a desktop frontend and MCP tool server (`strawhat mcp`). All models, API keys, auth, providers, and conversation history live inside **OpenCode**.
   - **13 built-in MCP tools (`strawhat mcp`)**: auto-registered in `~/.config/opencode/opencode.json` (`mcp.servers.strawhat`), giving OpenCode `take_screenshot`, `draw_annotations`, `clear_annotations`, `mouse_move`, `mouse_click`, `mouse_double_click`, `mouse_drag`, `mouse_scroll`, `type_text`, `key_press`, `list_windows`, `focus_window`, and `launch_app` over Wayland virtual input (`zwlr_virtual_pointer_v1` + `zwp_virtual_keyboard_v1`, Unicode/Cyrillic clipboard paste, automatic cursor restore).
   - **On-screen annotations & HUD text**: draws highlight boxes, underlines, arrows, circles, freehand strokes, floating text notes, a distinct AI cursor with click ripple, and a compact latest reply area (no TTS required).
   - **Ultra-compact draggable AI bar (`SUPER + Space`, `tiny-skia`)**: combines prompt input, live mic status, and the clipped latest reply in one tiny card (`268px` wide, collapsing to a `24px` mic pill). A single hidden OpenCode session ID (`~/.local/share/strawhat/opencode_session_id`) preserves full conversation context without cluttering the UI; reset anytime via **`↺`** or `strawhat ai reset`. Long/multiline input wraps cleanly without `...`.
   - **Voice & wake word**: native Rust **`strawhat voice-worker`** subprocess using **`ort`** + dynamically loaded **`libonnxruntime.so`** (zero Python/`venv`/`pip`), combining **GigaAM v4** (`v4_ctc.int8.onnx`), Sber **GigaAM-VAD** (`vad.onnx`), and **openWakeWord** ONNX models, or `whisper-api`.
6. **Settings UI (4 Tabs) & i18n (`Auto | EN | RU`)**
   - `strawhat settings [general|shortcuts|wallpapers|ai]` opens the clipped 4-tab overlay: **General** (language + live toggles), **Shortcuts** (interactive key rebinding), **Wallpapers** (Steam Wallpaper Engine compatibility status, auto-sync, launch UI via `linux-wallpaperengine`), and **AI Assistant** (OpenCode status/version + MCP session badge, optional `provider/model` override, wake words, toggles, Launch OpenCode TUI, New conversation, GigaAM v4 installer).
7. **Smooth Cursor Zoom (`SUPER + Scroll`)**
   - Instant Lua-native zoom on Hyprland with `zoom_detached_camera = true`; `SUPER + Middle Click` resets to `1.0`.
8. **Screenshot & Multilingual Neural OCR (`SUPER + Shift + S` / `SUPER + Shift + T`)**
   - Draggable icon-only annotation toolbar (`Select`, `OCR`, `Pen`, `Arrow`, `Rect`, `Highlighter`, 5 colors, undo, clear) saving PNG to `$XDG_PICTURES_DIR/Screenshots` and clipboard.
   - Pure-Rust **PP-OCRv5** neural OCR (`eslav`, `latin`, `cjk`, optional `korean`) in a short-lived `strawhat ocr-worker` subprocess.

## CLI

```text
strawhat daemon                                      Start background daemon (0% idle CPU)
strawhat super                                       SUPER tap cycle (Overview -> App Grid -> close)
strawhat overview / overview-ws <index> / apps       Open workspace overview or app grid
strawhat settings                                    Open 4-tab Settings overlay
strawhat switcher [next|prev] [--hold] [--same-app]  Switch windows (Alt+Tab or SUPER+~)
strawhat app-switcher [next|prev] [--hold]           Switch windows of the active app
strawhat search <query> / close                      Search or close active overlay
strawhat window <action>                             maximize|restore-or-minimize|minimize-active|minimize-id|maximize-id|close-id|snap-left|snap-right|snap-zone|snap-at-cursor|center|cycle|close
strawhat zoom <in|out|reset>                         Zoom toward cursor (native or fallback)
strawhat screenshot [region|ocr|full]                Capture/draw/OCR -> clipboard + folder
strawhat ocr-full / ocr-install [default|all|...]    Full-screen OCR / install PP-OCRv5 models
strawhat wallpaper <list|set|stop|status|sync|ui|install-engine|props>  Manage Wallpaper Engine via linux-wallpaperengine
strawhat mcp                                          Run stdio MCP server (auto-registered in OpenCode)
strawhat ai <toggle|ask|stop|clear|reset|models|listen|annotate|status>  Control AI assistant / list OpenCode models
strawhat voice <install|status|transcribe <wav>>     Install/run GigaAM v4 voice recognition
strawhat setup [--apply] [--compositor] [--mode floating|tiling]
strawhat status / quit / -V, --version
```

Supported `--compositor` targets: `auto`, `hyprland-lua`, `hyprland-conf` (Hyprland-focused core; `CompositorBackend` trait stays clean for adding other compositors later).

## Configuration (`~/.config/strawhat/config.json`)

Includes `language` (`auto`/`en`/`ru`), `window_mode`, `window_titlebar`, `csd_skip_classes`, `opaque_windows`, `focus_on_activate`, `dock_enabled`, `dock_autohide`, `pinned_apps`, `hidden_apps`, `follow_system_theme`, `wallpaper_engine` (`enabled`, `bg`, `fps`, `volume`, `silent`, `scaling`, `pause_on_fullscreen`, `sync_steam_ui`, `properties`, `monitors`, `extra_args`), `ai` (`opencode_bin`, `model`, `agent`, `attach_screenshot`, `computer_use_enabled`, `restore_cursor`, `screenshot_max_width`, `voice_enabled`, `wake_word_enabled`, `wake_words`, `stt_backend`, `stt_api_url`, `stt_api_key`, `stt_model`, `system_prompt`), and `shortcuts` (including `app_switcher_next`, `app_switcher_prev`, `ai_assistant`).

## Development

Build dependencies: Rust `1.95+` (no C GUI/fontconfig libraries required).

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

## License

Licensed under [GPL-3.0-or-later](LICENSE). Bundled DejaVu fonts are licensed under [LICENSE-DejaVu.txt](assets/fonts/LICENSE-DejaVu.txt).
