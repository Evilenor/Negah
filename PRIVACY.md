# Privacy

Negah sends nothing about you or your files. It has no telemetry and no accounts, and it goes online only
when you ask it to check for updates or to install one.

## Updates
Nothing happens on its own. When you press **Check for updates** in About, Negah makes one HTTPS request to
github.com for the newest release of Evilenor/Negah and reads the version from the address GitHub redirects
to. If there is a newer one, Negah asks before doing anything more. **Update now** downloads that release and
its signature from GitHub (which serves files from its own download hosts), checks the signature against the
key built into Negah, and only then replaces `negah.exe` and `negah_thumbs.dll`.

The requests name `Negah/<version>` and carry no identifier, cookie or file information. As with any web
request, GitHub sees your IP address. Your Windows proxy settings are used. Both buttons are gone under
Maximum privacy. The links in About open in your own browser.

## Always on
- DLLs load only from Windows or the app folder; DLLs from network shares or low-integrity files are refused.
- No crash dumps or error reports are created, and panic messages are not written anywhere.
- Thumbnails are not added to the Windows thumbnail cache.
- SVG files cannot read other files or network shares.
- The window title carries no file name, and the Open dialog's "last folder" trace is removed.

## Maximum privacy mode
Settings, then **Maximum privacy**. Print, Share, Copy, Copy path, Scan text, wallpaper and lock screen,
Open with, Show in Explorer and Uninstall are removed, including their shortcuts. The window is hidden
from screenshots, recording and screen sharing. JPG, PNG, WebP and GIF copies are saved without location,
camera, date, text or trailing data. Turning it off takes two deliberate clicks.

## Videos and subtitles
- **Resume** remembers where up to 200 videos were left. An entry is a salted hash of the file's size and
  its first and last 64 KB, plus a number of seconds: no name, path or date. The list is encrypted for your
  Windows account. Settings, then **Video**, turns it off and erases it; Maximum privacy does not look anything up in it or
  add to it. A program running as you, holding the same file, could still tell that you watched it.
- Subtitles are read on your PC and not copied or kept. A font file you pick for them is remembered by
  its path in `Software\Negah`.

## FFmpeg
Optional and not bundled. It is looked for only in `codecs\` beside the app, the WinGet links folder and
Program Files, never on `PATH`. It receives an open read-only file rather than a path, may use only pipes,
and runs at low integrity with a memory cap and no child processes. Note that the WinGet folder is
writable by your own user account.

## What Negah changes on your PC
All under `HKEY_CURRENT_USER`: `Software\Negah` (settings), file-type registrations, the *Edit with Negah*
menu entry, the *Open with Negah* and *Open privately with Negah* entries (added at the first start;
**Settings**, then **Windows**, chooses which appear or removes them), hiding the Photos menu entry, and an exclusion from Windows Error Reporting. **Uninstall** in
Settings reverts them. Optional Explorer previews also install a DLL in `Program Files\Negah`
(administrator permission).

## Limits
- Menus inside Windows' own Open and Save dialogs are not controlled by Negah.
- Windows keeps its own traces (Prefetch, page file, Explorer history).
- Setting a wallpaper keeps a copy in `%LOCALAPPDATA%\Negah`.
- Nothing can stop a camera pointed at the screen.
