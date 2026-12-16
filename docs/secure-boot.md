# Secure Boot

MooLux images are **not signed for Secure Boot**. With Secure Boot on, the computer refuses
to start the USB stick or the installed system, usually with a "Secure Boot violation" or
"invalid signature" message, or by silently starting Windows instead. Turn it off first.

## Before you change anything: BitLocker

If Windows is on the computer, BitLocker (or "device encryption") may ask for its **recovery
key** after Secure Boot is changed. Save that key first
(<https://account.microsoft.com/devices/recoverykey>, or Windows Settings → BitLocker).
Without it the Windows files cannot be opened.

## Turning it off

1. Open the firmware settings: press the key below repeatedly right after power-on. From
   Windows: Settings → System → Recovery → Advanced startup → Restart now → Troubleshoot →
   Advanced options → UEFI Firmware Settings.
2. Find **Secure Boot** (often under *Security* or *Boot*) and set it to **Disabled**.
3. Save and exit (often F10).

| Maker | Setup key (usual) |
| --- | --- |
| Lenovo | F1 or F2 |
| Dell | F2 |
| HP | Esc, then F10 |
| ASUS | F2 or Del |
| Acer | F2 or Del (may require setting a supervisor password first) |
| Intel NUC | F2 |

Keys and menu names differ between models; check the maker's manual if these do not work.
