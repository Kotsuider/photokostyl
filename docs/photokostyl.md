# PhotoKostyl

## Retouch an open document

Find the tools under **Edit → Retouch**.

- **Remove with LaMa** composites the visible layers around the current selection and puts the result on a new layer with a mask. The selected area must be opaque. The model loads on first use, uses CUDA when available, and stays loaded until **Unload LaMa Model** or app exit.
- **Capture Fill Area** remembers the current selection in the current document. Select a solid rectangular source area in the same document, then choose **Fill with Sample**. PhotoKostyl repeats the visible RGBA sample from the upper-left corner of the captured area and clips it to the captured mask. This tool uses only the editor's Rust engine.

Right-click, or press and hold, the Eraser slot in the left toolbar to open its flyout. **Remove with LaMa** runs on the selection. **Fill with Sample** uses the first click to capture the fill area and the second click to apply the selected sample. Use **Edit → Retouch → Capture Fill Area** to replace a captured area.

Both edits work on 8-bit documents and add one undo step. Running them through MCP uses the same commands as the menu. The Type tool's font-size field responds to the mouse wheel on hover. The font chooser can occupy up to 82% of the window height and scrolls through the remaining fonts.

## Windows runtime

Put the existing LaMa runtime under `LaMa` next to the desktop executable. Its layout is `runtime/python.exe`, `model/code` and `model/weights/lama_large_512px.ckpt`. An absolute path in `lama-runtime-path.txt` beside the executable, or in `PHOTOCRAFT_LAMA_HOME`, can point to another installation. The app starts the inference process on demand and sends only the image patch and mask through pipes.

The Windows runtime used for this fork came from the existing PhotoCraft LaMa integration. Its model code and checkpoint were sourced from BallonsTranslator. The runtime, model code and weights are supplied separately and retain their original licences. PhotoKostyl loads them from disk.

The runtime folder is selected in this order: `PHOTOCRAFT_LAMA_HOME`, the absolute folder named in `lama-runtime-path.txt` beside the executable, then `LaMa` beside the executable. To try different weights, use a separate runtime folder so the original is still available. Keep the same layout and filename. The current loader expects a compatible PyTorch checkpoint with a `gen_state_dict` for the large LaMa generator and loads it with `large_arch=True` and `use_mpe=False`. A checkpoint for a different architecture or a different format needs a loader change. Use checkpoints from sources you trust. Unload the model or restart the editor before trying another checkpoint.

## Connect MCP

The desktop app starts the authenticated loopback control link on launch and publishes its connection in its settings directory. Keep `photocraft-cli.exe` beside `photocraft.exe` and run this command for the MCP client:

```text
photocraft-cli.exe mcp --when-closed launch
```

Pass absolute paths to `doc_open` and `doc_save` for mounted drives and shares. `doc_open` imports supported document formats into the editor. `file_read` reads arbitrary regular files, including text and binary files, in chunks of up to 64 KiB and returns the next byte offset. The desktop editor uses the permissions of the Windows account running it. Relative paths use the configured agent folders. For a native directory bundle, opening it by absolute path also makes it the document's save-back target.

The retouch commands are `edit.captureSampleFillArea`, `edit.fillWithSample`, `edit.removeWithLama`, `edit.loadLamaModel` and `edit.unloadLamaModel`.

## Build

See [Windows prerequisites](development.md#windows-source-builds). Check out craft-i18n at the revision in `craft-i18n.rev` and set `CRAFT_I18N_DIR` to its absolute directory to embed Russian and the other interface catalogs. Build the desktop and bridge together with:

```powershell
cargo build --locked --release -p photocraft -p photocraft-cli
```

Place both executables in the same install directory. A `portable.txt` marker beside them puts settings and recovery under that directory's `PhotoCraftData`.
