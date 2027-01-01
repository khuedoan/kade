# Preview a host file

Point at a file name in the active pane and press **Alt+Shift+Q** on Linux or **Cmd+Y** on macOS. If the pointer is elsewhere, Kade opens the first file in view. Use **Left** and **Right** to move between files. For a remote file, Kade shows the download progress. Press **Esc** to stop the download and return to the shell.

Use **Preview file** or **Preview visible file** to open a file in a split beside the focused pane. In the file picker, press **Enter** to open a split or **Space** for a local quick preview. From a quick preview, select **Open in pane** to make it a shared split. You can move it, resize it, or close the terminal that opened it. Other connected clients can see the path and open the file. With workspace restore enabled, the host saves the path and layout. Each client reads the current file contents. Use **Pane actions** (…) to change files, save a copy, open the system viewer, or close the pane. Keep the preview in the dialog to avoid sharing the path.

You can preview files in a local terminal or on a workspace host over a Unix socket or [Iroh](host-setup.md#connect-over-iroh). Update the host and desktop together. The host checks paths in the current directory of the pane. For example, after `cd project`, Kade can open `notes.md`, `./src/main.rs:12:4`, and `"release notes.pdf"`. For local relative paths on macOS, the shell must report its current directory with OSC 7.

Quick previews and file panes refresh when you save or replace the file. The host watches the files and sends changes over one private stream. Kade reads each open file again after a reconnect. If the file disappears, the preview shows an error until the file returns. If the filesystem does not send change events, reopen the preview to refresh it. The system viewer opens a separate copy. Open it again to see the updated version.

Kade also recognizes absolute paths, paths below `~/`, and OSC 8 links that start with `file:///` or `file://localhost/`. Kade checks unquoted paths with spaces, such as `/tmp/release notes.pdf` and `release notes.pdf`. If several paths match the pointer, Kade prefers an OSC 8 link or the longest match. Use quotes to mark the full path when it contains adjacent spaces or shell punctuation, such as `"release #1.png"`.

Kade keeps each path once in screen order. To filter the list, select **Preview visible file** in the [command palette](default-keymaps.md). If there is only one match, it opens immediately. To enter an absolute path yourself, select **Preview file**. If the file is in view, **Left** and **Right** move through the same list. Otherwise, Kade opens only that file.

| Action | Keys |
| --- | --- |
| Open the previous or next file in the list | Left or Right |
| Scroll through text | Up, Down, Page Up, or Page Down |
| Scroll across source code or a wide table | Shift+Left or Shift+Right |
| Go to the previous or next PDF page | Page Up / Page Down or Up / Down |
| Go to the first or last PDF page | Home or End |
| Open in the system viewer | Ctrl+O or Cmd+O |
| Save a local copy | Enter, Ctrl+S, or Cmd+S |
| Close the local quick preview | Space or Esc |
| Close a shared file pane | Alt+W or Cmd+W |

## Supported files

For UTF-8 files up to 256 KiB, Kade formats Markdown, highlights source code in supported languages, and displays TSV files as tables. Tables can have up to 512 cells. Kade shows the source text for larger tables and TSV files with different numbers of columns in each row. Links in Markdown show their labels. HTML stays plain text.

Kade renders static SVG files up to 256 KiB. It does not load external files. Complex SVGs with filters, masks, patterns, or linked shapes can fall back to source text.

Kade previews PNG, JPEG, GIF, WebP, BMP, ICO, TIFF, and PDF files up to 8 MiB. GIF, animated PNG, and animated WebP play while the preview is open. Kade displays a still image when the animation exceeds 120 frames or its decoded frames exceed 32 MiB. If Kade cannot display a file, you can save the loaded bytes or open a temporary copy with the system viewer. For larger files on Iroh, use [Download file](remote-access.md#download-a-file).

The image preview has a limit of 4096 pixels per side and a decoder allocation limit of 64 MiB. If an image exceeds these limits, use **Save a copy** or **Open in system viewer**.

Kade reads the PDF once and renders each page on request. Use the arrows below the page to move through a PDF. The arrows in the header switch files.

The [Mac app](installation.md) uses the macOS PDF reader in a separate process. The Linux Nix package and the Nix desktop shell include Poppler. For other installations, put Poppler's `pdfinfo` and `pdftoppm` in `PATH`. If Kade cannot read the PDF, you can still use **Save a copy** or **Open in system viewer**.

## Display images in terminal output

Programs can send images and animation frames with the Kitty graphics protocol. Use direct transmission for PNG, RGB, or RGBA data. Programs can place images with Unicode placeholders. Kade uses a 3 MiB image budget per terminal screen.

On a host, a program can also send an absolute file path or a temporary file, and on Linux a shared memory name. The host reads the image and sends image data to the desktop. The desktop never opens a path from a graphics command. Use direct transmission when you run the program on a different machine from the Kade host.

For a raw image file, use a private file with a `.rgb`, `.rgba`, or `.raw` extension. Use a temporary file with `tty-graphics-protocol` in its name in the temporary directory. For raw shared memory, use a name such as `/kitty-image`. Temporary files and shared memory must belong to the host user and have one link. Kade checks the file identity again before it removes a temporary source.

## Open a local copy

Choose **Open in system viewer** only for files you trust. Kade gives the viewer a temporary copy of the previewed data. It selects the file extension from the contents and generates a local name. It opens text and SVG source as `.txt` and unknown binary data as `.bin`. Changes to this copy stay on your computer. Kade tries to remove the temporary copy when it quits.

Select **Save a copy** and choose a new file name in the system picker. Kade keeps existing files intact.

On macOS and Wayland, drag **Save a copy** into a file manager to export the loaded preview. Kade uses the bytes you viewed, even if the host file has changed. Kade removes the private temporary copy when you quit.

For folders or larger files, use [Download file](remote-access.md#download-a-file). Drag the **Saved** notice to pass the local file or folder to another app.

## Open web links

Hold **Ctrl** or **Cmd** and click an HTTP or HTTPS link in the terminal. Kade detects OSC 8 links and plain URLs on one line. Kade opens the link in your system browser. For a remote loopback link, [allow the port on the Iroh publisher](desktop-control.md#open-a-file-or-link). The same action on a file link opens the download dialog on Iroh or a preview for local files.

## Insert local files in a terminal

On macOS, drag a file or folder from **Insert host path** into Finder.
Kade waits for Finder to choose a destination before downloading anything.
Press **Esc** to cancel a download in progress. Existing files stay intact.

On macOS, press **Cmd+C** in a file preview to copy the file. Paste it in Finder
or another terminal. Kade keeps a private copy until you quit. If a download
is still running, a later clipboard change cancels the clipboard update.

Drop up to eight files on a terminal pane, or copy files in your file manager and press **Ctrl+Shift+V** or **Cmd+V**. Kade uses the file list from the clipboard. Plain text stays text.

On a local Unix terminal, Kade inserts the quoted local paths directly. On Iroh, choose regular files within the [copy limits](remote-access.md#copy-limits). On a Unix desktop, you can also drop a [folder](remote-access.md#insert-a-file). Select the file or folder itself. Inside a folder, Kade keeps symbolic links that point within the folder. It skips sockets, FIFOs and devices.

1. Check the destination host and file names.
2. Choose **Upload** or press **Ctrl+Enter**.
3. Keep the original terminal in focus until all files finish. The notice shows the current file and the percentage sent.
4. Check the quoted host paths in the terminal. Press **Enter** to run the command.

To [cancel the upload](remote-access.md#insert-a-file), press **Esc** or select **Cancel copy**. Switching panes also cancels the upload. Completed files stay on the host. Kade inserts the paths before any keys you typed during the upload, including Enter. If you cancel, Kade discards the paths and the pending keys. If you type more than 256 key events, Kade discards the entire sequence. If a dialog has focus when the upload finishes, Kade copies the paths to your clipboard.

Use [client control](desktop-control.md) to open a file on the desktop from a hosted terminal.
