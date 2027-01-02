# Plan: a new file and text transfer

This replaces the "p2p" page. Nothing is built yet.

## What is wrong today

Read in the code, not tried out:

- One connection at a time. A file waiting for an answer blocks everyone else.
- A transfer says "finished" even if writing to the disk failed.
- An empty file never finishes.
- When the sender drops out, the receiver isn't told.
- The sender loads files faster than the network takes them, so a big file fills the memory.
- Text counts as sent without the other side confirming it.
- Contacts are saved by address, which can change.
- Finding devices means trying every address, and only shows numbers.
- Nothing is encrypted or paired. The app doesn't check who connects, so a website open in a browser can probably do it too.
- If another program uses port 15446, or one connection crashes, the whole app closes.

## The page

It is called **Send**. Devices are on the left, the chosen one is on the right.

- **Devices** appear by themselves, with their names. Paired ones stay listed when they're away. "Type an address instead" stays as a backup.
- **Sending:** pick a device, then drop files or folders anywhere on the right, choose them with a button, or paste text.
- **Transfers** are listed below, in both directions, each with its progress, and Cancel, Try again or Show in folder.
- **A new device** first asks for the PIN that the other one shows.

The tabs, the contacts list and the scan go away.

## How it works

### One shared part for casting and transfers

A new Rust package, `src-tauri/link`, finds devices, pairs them and encrypts the connection. It starts from the casting code. Transfers use it first, and casting moves to it in step 4. `companion/core` is the same thing for the phone.

**Pairing is shared.** Pair a phone once, and it can cast, send and receive. Each device has its own switches for what it may do, so a TV doesn't have to be able to send files. Keys are stored as casting does now: locked to your user on Windows, readable only by you on Linux.

### Finding devices

Every device answers to `_isaac-utils._tcp` with its name, its ID and what it can do. Asking works as casting does now. Answering is new for computers. The package `mdns-sd` can do it; if it doesn't answer our way of asking, we write that part ourselves with `simple-dns`, which we already have. A switch hides the computer, for use on other people's Wi-Fi.

### Pairing and encryption

The encryption stays as it is in casting, as both the computer and the phone already have it.

**The PIN step has to change.** Today, someone who gets in between two devices while they pair can work out the PIN in moments, as there are only a million. The new step checks the PIN bit by bit, as Bluetooth does, so each try gives an attacker a one in a million chance. A wrong PIN is replaced by a new one. For you nothing changes: type the 6 digits that the other device shows.

### Transfers

- They run in Rust, each on its own connection, so a big one doesn't hold up a small one.
- The sender lists the files first. The receiver checks the disk space and the names, then answers.
- Files are read only as fast as the network takes them.
- A file is written as `name.part`. Only when it is fully on the disk and its checksum matches does it get its real name, and only then does either side say "finished".
- If the connection drops, both sides say so within about 15 seconds. The transfer carries on from where it was once the device is back, unless the file has changed.
- A file never overwrites another, it becomes `name (2)`. Names can't point outside the chosen folder.

### Room for the phone

These are in the design from the start, so nothing has to be replaced later:

- Either side can send over a connection, whoever opened it. A sleeping phone can't be reached, so the computer keeps what it has for it until the phone connects.
- Everything sent says what it is: files, text or a picture, and whether it's meant for the clipboard.
- There is a message for "please send me a picture".
- A device ignores messages it doesn't know, and says what it can do.

## Firewall

All devices listen on TCP 27800, and UDP 5353 for being found. Port 15446 goes away.

| | What happens |
|---|---|
| Windows | It asks once whether Isaac Utils may use the network, as it does today. That covers both ports. If you said no, the page explains how to change it. |
| Fedora (GNOME and KDE) | Nothing to do. Its default settings allow ports above 1024. |
| Other Linux | Some block it. The page shows the command to open both ports. |

Sending to a device works even if your own firewall is closed. Only being found and receiving need it open.

## The phone

### The app

The new ID is `ca.isaacoram.utils`, and the name is Isaac Utils. It counts as a new app, so the old one has to be uninstalled and everything paired again, including the Fire TV. This happens once, in step 4, together with the move to shared pairing.

It keeps aiming at Android 16 for now. Aiming at Android 17 adds a question about using the local network.

### Sharing

- **Phone to computer:** Share, then Isaac Utils, then pick the computer.
- **Computer to phone:** arrives when the app is open. Otherwise it waits on the computer until you open it.

### A picture straight to the computer

1. Tap the Quick Settings button, or Picture in the app. The phone has to be unlocked.
2. The camera opens inside our app, with the computer's name at the top. It connects right away, so you see whether the computer is there before you take the picture.
3. Take the picture. It is on the computer's clipboard a moment later. The camera stays open for the next one.

We use our own camera screen, as some camera apps also save to the gallery. Our pictures never have a location in them.

**Several computers:** it uses the last one. Tap its name to switch.

**None reachable:** the picture waits in the app's private storage, and is sent when the computer is back and the app is open. Until then you can send it to another computer, save it to the phone or delete it. It never goes to the gallery by itself.

**Several pictures in a row:** the clipboard holds the newest. A small window on the computer lists them all, each with Copy, Save and the picture to drag.

On the computer, pictures are kept in a temporary folder for a day, unless you save them.

**Can the computer ask for a picture?** Only partly. Android doesn't let an app open the camera from the background, so the phone shows a notification and you tap it. To hear the question at all, the app has to keep running with a permanent notification. So this comes last, and is off unless you turn it on.

### The clipboard on Linux

| | Putting a picture on the clipboard from the background |
|---|---|
| Windows | Works. |
| KDE | Works, there is an official way for it. |
| GNOME | There is no official way. An older way (through X11) probably works, but has to be tried on a real GNOME desktop. |

**If it doesn't work:** a notification appears, and clicking it opens the small window. Pressing Copy there works everywhere, as the window is then the one in use. Dragging the picture out also has to be tried on Wayland, so Copy stays the main way.

On Linux, the picture stays on the clipboard only while Isaac Utils runs.

## Steps

Each one works by itself and gets its own pull request.

1. **Devices and text.** Computers find each other by name, pair with a PIN and send text. The old page stays next to it. *Test: two computers, Windows and Fedora, both ways, also with a wrong PIN and with a typed address.*
2. **Files and folders.** Several at once, with the checksum and honest errors. The old page, its port, the scan and the `test-p2p-client` files go. *Test: a big file, an empty one, a folder, a full disk, and pulling the cable.*
3. **Carry on after a break.** Transfers resume, also after restarting the app, and wait for a device that is away. *Test: turn off the Wi-Fi halfway, then close the app halfway.*
4. **The phone app's new ID.** Casting moves to the shared pairing and the safer PIN, on the computer, phone and TV together. *Test: pair once, then cast screen and sound to both.*
5. **Share with the phone,** in both directions. *Test: a photo, a big video and a link.*
6. **Pictures to the clipboard.** Starts with a tiny test on GNOME and KDE of what the clipboard allows. *Test: paste into Claude, Gemini and an email.*
7. **The computer asks for a picture.** Only if you still want it by then.

Most of it can be tested without a screen, with two stand-in devices on one computer. New packages must be at least 7 days old.

## Questions for you

The first answer is what I'd do.

1. **Without asking first?** Text and pictures from paired devices arrive right away, files ask. Each device gets a switch to always accept its files. Or should files from paired devices never ask?
2. **Where do files go?** Straight into Downloads, and you can change it. Or ask every time?
3. **How big are the pictures?** Shrunk to 2560 pixels on the long side, which is quick and still readable, with a switch for full size. Or always full size?
4. **Location in photos you share?** Removed, with a switch to keep it. For kinds of photos where that isn't possible, it says so first. Or always leave photos as they are?
5. **The separate Windows app, Isaac's Simple Screencast:** can it stop working with the phone and TV after step 4? Keeping it means keeping the old pairing too.
6. **Is your Fedora desktop GNOME or KDE?** That decides which one gets tested most.
