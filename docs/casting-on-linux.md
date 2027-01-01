# Casting on Linux

Isaac Utils casts your screen with parts that Linux distros keep in separate packages. The deb and rpm ask for most of them, but some need an extra step. Restart Isaac Utils after installing anything here.

Casting needs a desktop that lets apps share the screen, which GNOME, KDE Plasma and most others do. It opens its own window to pick one.

## "No video encoder works", or there is no sound

Install these:

**Fedora**

```sh
sudo dnf install pipewire-gstreamer gstreamer1-plugins-good gstreamer1-plugins-bad-free gstreamer1-plugin-openh264
```

**Debian and Ubuntu**

```sh
sudo apt install gstreamer1.0-pipewire gstreamer1.0-pulseaudio gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly
```

Casting the screen needs at least Debian 12 or Ubuntu 24.04.

**Arch**

```sh
sudo pacman -S gst-plugin-pipewire gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-plugin-va
```

The AppImage can't use the system's video packages, so use the deb or rpm to cast.

## "Casting is using your processor, not your graphics card"

Casting works, but costs more processor time. Some older cards can't make this kind of video (H.264) at all. Otherwise, it's usually the driver:

**AMD on Fedora**

Fedora leaves H.264 out of its driver. First set up [RPM Fusion](https://rpmfusion.org/Configuration), then run:

```sh
sudo dnf swap mesa-va-drivers mesa-va-drivers-freeworld
```

**AMD on Debian and Ubuntu**

```sh
sudo apt install mesa-va-drivers
```

**Intel**

Install `intel-media-driver` from RPM Fusion on Fedora, `intel-media-va-driver` on Debian and Ubuntu, or `intel-media-driver` on Arch.

**NVIDIA**

Use NVIDIA's own driver, not the built-in one (nouveau). It also needs GStreamer 1.24 or newer, which Debian 13 and Ubuntu 24.04 have. On Fedora, [RPM Fusion's guide](https://rpmfusion.org/Howto/NVIDIA) explains how to install the driver. Include the part about CUDA and NVENC.

There is more in [Fedora's guide](https://fedoraproject.org/wiki/Hardware_Video_Acceleration) and [Arch's guide](https://wiki.archlinux.org/title/Hardware_video_acceleration).

## The phone or TV isn't found

A firewall may keep its answer out. Use **Type an address instead** on the Cast page, with the address that the phone or TV shows.

## Finding out more

Start Isaac Utils from a terminal and open **Cast**. It prints which encoder it uses, and why the ones before it didn't work:

```sh
isaac-utils
```

To try only one, name it. The names are `VA-API`, `VA-API, low power`, `NVENC`, `NVENC, copying`, `x264` and `OpenH264`:

```sh
ISAAC_UTILS_ENCODER=x264 isaac-utils
```

Pairings are in `~/.config/isaacs-simple-screencast/settings.json`, which only your user can read.
