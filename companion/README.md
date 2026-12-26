# isaacs-simple-screencast

Mirrors an Android phone to a Fire Stick, or any other Android device, over your Wi-Fi. Also plays a Windows PC's sound on your phone. No Chromecast, account or cloud server.

> [!WARNING]
> This project was heavily created with AI. It is a personal tool, shared as is.

The phone finds the TV by itself, and pairs with it once using a PIN shown on the TV. Only paired phones can cast to it.

## Install

Both devices use the same `isaacs-simple-screencast.apk`.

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

## Play a PC's sound on your phone

For a PC without speakers. The phone keeps playing while it's locked or you use other apps.

1. On the phone, open the app and tap **Receive on this device**.
2. On the PC, start `isaacs-simple-screencast.exe`. It has no window, only an icon near the clock.
3. Click the icon, then **Play sound on** your phone. The first time, type the PIN the phone shows.

To stop, click the same line again, or use the notification on the phone. If the PC sleeps or the Wi-Fi drops, the phone waits up to an hour for the sound to come back. After that, open the app on it again.

**Start with Windows** in the same menu starts the app when you sign in, and carries on playing if it was on.

## Build

Needs the Android SDK and JDK 17 or newer.

```powershell
.\gradlew :core:test :app:assembleDebug
```

- `core`: connection protocol, with no Android code, so other platforms can use it
- `app`: the Android sender and receiver
- `pc`: the Windows tray app, in Go. It speaks the same protocol as `core`

The app is built to `app/build/outputs/apk/debug/app-debug.apk`.

The Windows app needs [Go](https://go.dev/dl/). From `pc`:

```powershell
go test .
```

```powershell
go build -ldflags "-H=windowsgui -s -w" -o ../isaacs-simple-screencast.exe .
```

### Release

1. Raise `versionCode` and `versionName` in `app/build.gradle.kts`.
2. Run:

```powershell
.\gradlew :core:test :app:assembleRelease
```

The app is built to `app/build/outputs/apk/release/app-release.apk`.

Releases are signed with `keystore.jks`, using the passwords in `key.properties`. Neither is in git, so back both up: Android only installs an update signed with the same key. Without them, you'd have to uninstall the app and pair again.

## License

[MIT](LICENSE)
