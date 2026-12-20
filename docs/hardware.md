# What has been tried on which hardware

Only what somebody actually ran is listed. "Not tried" means exactly that: it may work, nobody
has looked. Last updated 2026-12-21 for MooLux 7.1.x.

## Machines

| Machine | Result |
| --- | --- |
| **Intel NUC** (NUC7i7BNH class): Core i7-7567U, 12 GB, NVMe, Intel graphics `8086:5927`, Intel Wireless `8086:24fd` + Bluetooth `8087:0a2b`, Ethernet `8086:15d8`. Installed frugally beside another system. | **Daily test machine.** Boots from the disk, desktop and login, Wi-Fi (WPA2; the machine is on the network through `wlan0`), USB keyboard and mouse, NVMe, audio output (the sound path is checked by its streams and by the card being held and released; listened to by ear: not by the author of this table), browser audio through the mixer, A/B update with trial boot and rollback, `desk remote`. A Bluetooth earbud is paired; audio over it was not re-checked for 7.1.10. The wired Ethernet port was not tested separately. No webcam and no battery or backlight on this machine, so camera, battery, brightness and suspend are **not** checked here. |
| QEMU/KVM (`tests/qemu.py`) | Everything in `tests/run.sh`: boot, disks, USB, NICs (virtio, e1000, igb), install, frugal install, UEFI and BIOS ISO, sound, microphone. QEMU has no Wi-Fi hardware (the `wifi` group needs the lts image and a mac80211 simulator) and no Bluetooth. |
| VirtualBox | The `.vmdk` disk image is made and booted **from its disk in QEMU** (`scripts/make-vm-image.py`); it has **not** been opened in VirtualBox. |
| VMware | Same: `.vmdk` made, not opened in VMware. |
| Ventoy stick (BIOS and UEFI) | **Not tried.** The ISOs are hybrid BIOS/UEFI; the check is written in [release.md](release.md#ventoy). |
| Laptops (Intel and AMD, Realtek and MediaTek Wi-Fi, touchpad, suspend, brightness, battery, HiDPI) | **Not tried: no laptop has been used yet.** The code for them exists (several batteries are combined, suspend, brightness) and has unit tests, but it has not met real laptop hardware. |

## Features by hardware

| Feature | Status |
| --- | --- |
| Intel graphics (`i915`, lts kernel) | works on the NUC |
| AMD graphics (`amdgpu`), newer Intel (`xe`) | drivers are in the lts image; **not tried** |
| NVIDIA | no driver (nouveau is not shipped); expect the plain framebuffer |
| Wi-Fi: Intel 8265 | works (WPA2); WPA3 (SAE, hash-to-element) has unit tests, **not tried** against a real access point |
| Wi-Fi: Realtek, MediaTek, Broadcom | not tried |
| Bluetooth: Intel 8265, earbuds (A2DP, microphone over HFP) | an earbud is paired on the NUC; audio over it not re-checked for 7.1.10; QEMU has none |
| USB webcam (UVC) | permitted for the browser; **not tried with a camera** |
| Sound: Intel HDA | works on the NUC |
| Suspend / resume, brightness, battery, lid | **not tried on a laptop** |
| Secure Boot | must be off, see [secure-boot.md](secure-boot.md) |

## Add your machine

Run this on the machine and send the result (it removes passwords, Wi-Fi names, MAC addresses,
public IP addresses, the computer's name and user names; read it before you share it):

```sh
moolux diag /tmp/diag.txt
```

Then say, in one line each, what worked and what did not: boots (BIOS or UEFI), picture, keyboard,
touchpad, Wi-Fi (which chip is in the diag: `lspci | grep -i network`), sound (speaker, headphone
jack, microphone), Bluetooth, suspend, brightness keys, battery. Open an issue titled with the
machine's model.
