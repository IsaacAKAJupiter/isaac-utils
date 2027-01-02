# Isaac Utils for phones and TVs

The phone and TV app of [Isaac Utils](../README.md), which a computer can cast to. It shows a PC's screen, or only plays its sound. It sends text, photos and other files to your computers and receives them from there. It also mirrors an Android phone to a Fire Stick, or any other Android device, over your Wi-Fi. No Chromecast, account or cloud server.

> [!WARNING]
> This project was heavily created with AI. It is a personal tool, shared as is.

The phone finds the TV by itself, and pairs with it once using a PIN shown on the TV. Only paired phones can cast to it.

## Install

Both devices use the same `isaacs-simple-screencast.apk`, which is with the [releases](https://github.com/IsaacAKAJupiter/isaac-utils/releases) of Isaac Utils.

Before version 0.6.0 this was another app, called Isaac's Simple Screencast. Uninstall that one first, as the two can't receive at the same time, and pair everything again.

**Fire Stick**

1. Go to Settings → My Fire TV → About and press the device name 7 times to unlock Developer options.
2. In Developer options, turn on ADB debugging.
3. Find the stick's IP address in About → Network, then run this with that address, and accept the prompt on the TV:

```powershell
adb connect 192.168.1.20:5555
```

```powershell
adb -s 192.168.1.20:5555 install -r isaacs-simple-screencast.apk
```

**Phone**

Turn on USB debugging in Developer options, plug it in, and run:

```powershell
adb -d install -r isaacs-simple-screencast.apk
```

## Use

1. Open the app on the TV.
2. Open the app on the phone and tap the TV's name. If it isn't listed, tap **Type an address instead** and use the address the TV shows.
3. The first time, type the PIN from the TV.
4. To stop, use the app or its notification.

### Text and files

- **From the phone:** pick **Share** in any app, then **Isaac Utils**, then the computer. The first time, pair with it there, using the PIN that the computer shows. You can also send from **Text and files** in the app.
- **From a computer:** pick the phone on the Send page. It arrives while the app is open on the phone. Otherwise it waits on the computer until you open the app. Text arrives right away. Files ask first, unless you turn on **Always accept its files**, and go to Downloads (Android 10 or newer).

If the connection breaks, it carries on where it was. The phone gives up sending when the computer stays away for 10 minutes.

Photos are sent as they are, with details such as the place. **Leave out photo details** removes them from JPEG and PNG photos. For other kinds, such as HEIC, and for videos, that isn't possible, and the app says so before you send.

### A picture on the computer's clipboard

Tap **Picture to a computer** in the app, or its Quick Settings button, which you can add by editing Quick Settings. The camera opens with the computer's name at the top. Tap the name to switch to another one. Each picture goes straight to that computer's clipboard, ready to paste.

Pictures are made smaller, to 2560 pixels on the long side, which you can change under the button. They have no location in them and never go to the gallery. If the computer is away, a picture waits in the app until it's back. The computer keeps them for a day, in its list on the Send page.

A computer can also ask for a picture, with **Ask for a picture** on its Send page. The phone then shows a notification, and tapping it opens the camera. This works while the app is open. To have it work all the time, turn on **Let computers ask for a picture** under **Text and files**. The app then keeps running, with a notification that stays. When the phone lies unused for long, Android may still keep it from hearing the computer.

### Casting without opening the app

To cast without opening the app, tap **Add a button to Quick Settings** in it (Android 13 or newer; on older versions, edit Quick Settings yourself). The **Cast to TV** button casts to the TV you used last, and stops the cast when tapped again. Hold it to open the app.

To make every phone pair again, use **Forget paired devices** on the TV's waiting screen. Both devices need the same version of the app.

Turn on **Play sound on the TV** to send sound too (Android 10 or newer). It mutes the phone while casting. Android asks for the microphone permission, but the microphone is never started. Some apps block sound capture and stay silent.

**Resolution** and **Frames per second** set the most the cast will use, and can be changed while casting. The phone and TV tell each other what they support and use the best both can handle. If the TV still shows far fewer frames than the phone makes for 5 seconds, the cast steps down: resolution first, then frame rate. It stays there until you change a setting or cast again.

If the Wi-Fi drops, the cast picks up again by itself as long as it comes back within a minute.

Press OK on the TV remote (or tap, on a phone or tablet) during a cast to pause, stop, or hide the stats. While paused, nothing is sent and sound plays on the phone again.

While the phone is sideways, the picture fills the TV, which trims the ends of a long phone screen. To see all of it, pick **Show whole picture** in the same menu.

The line at the top of the TV shows how the cast is doing:

| | Good |
|---|---|
| Format | `H264` |
| fps while things move | close to your setting |
| buffer | under 100 ms |
| freezes | not climbing |
| sound | a level in dB while something plays |

## Cast a PC

1. Open the app on the receiving device. On a phone, tap **Receive on this device**.
2. On the PC, open **Cast** in Isaac Utils. On Linux, this [may need more packages](../docs/casting-on-linux.md).
3. Pick **Screen and sound** or **Only sound**, then click **Cast** next to the device. The first time, type the PIN it shows.

On Linux, your desktop asks which screen to cast.

You can pause, stop, and change the monitor, resolution and frame rate there during a cast. Closing the window doesn't stop anything: Isaac Utils stays near the clock.

**Only sound** is for a PC without speakers. The phone keeps playing while it's locked or you use other apps. If the PC sleeps or the Wi-Fi drops, the phone waits up to an hour for the sound to come back. After that, open the app on it again. It also carries on after Isaac Utils restarts. A screen cast never starts by itself.

With sound on, the picture is a little later, to match the sound. Turn off **Send sound** for the least delay. Protected video, such as Netflix in some browsers, shows up black. On Windows, a monitor turned sideways can't be cast yet.

## Build

Needs the Android SDK and JDK 17 or newer. Run everything from this folder.

```powershell
.\gradlew :core:test :app:assembleDebug
```

- `core`: connection protocol, with no Android code. `src-tauri/link` and `src-tauri/cast` of Isaac Utils speak the same protocol
- `app`: the Android sender and receiver

The app is built to `app/build/outputs/apk/debug/app-debug.apk`.

### Release

Raise `versionCode` and `versionName` in `app/build.gradle.kts` when the app has changed. Every release of Isaac Utils builds it and adds it to the installers. To build it yourself:

```powershell
.\gradlew :core:test :app:assembleRelease
```

The app is built to `app/build/outputs/apk/release/app-release.apk`.

Releases are signed with `keystore.jks`, using the passwords in `key.properties`. Neither is in git, and GitHub only has them as secrets, which can't be read back. So back both up: Android only installs an update signed with the same key. Without them, you'd have to uninstall the app and pair again.

## License

[MIT](LICENSE)
