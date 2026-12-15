#!/usr/bin/env sh
# Fetch an Alpine kernel and the drivers MooLux loads at boot.
#   KERNEL_FLAVOR=virt (default)  small, for QEMU/KVM      -> build/
#   KERNEL_FLAVOR=lts             real x86_64 hardware     -> build/lts/
set -eu

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
FLAVOR="${KERNEL_FLAVOR:-virt}"
MIRROR="https://dl-cdn.alpinelinux.org/alpine/latest-stable/main/x86_64"
# Sound firmware (SOF) is in the community repository, signed with the same key.
COMMUNITY="https://dl-cdn.alpinelinux.org/alpine/latest-stable/community/x86_64"
case "$FLAVOR" in
    virt) OUT="$ROOT_DIR/build" ;;
    lts) OUT="$ROOT_DIR/build/lts" ;;
    *) echo "KERNEL_FLAVOR must be virt or lts" >&2; exit 1 ;;
esac

# Wanted drivers; their dependencies are added automatically, absent ones are skipped.
WANTED="virtio_pci virtio_net virtio_blk virtio_scsi
    e1000 e1000e igb igc ixgbe r8169 realtek tg3
    i40e ice mlx4_en mlx5_core bnxt_en bnx2 bnx2x ena vmxnet3 vmw_pvscsi hv_netvsc hv_storvsc
    megaraid_sas mpt3sas
    veth tcp_bbr sch_fq
    ahci nvme sd_mod sr_mod usb_storage uas xhci_pci ehci_pci usbhid hid_generic
    evdev psmouse virtio_input hid_multitouch i2c_hid_acpi
    uvcvideo
    zram ext4 overlay vfat exfat ntfs3 nls_cp437 nls_ascii nls_iso8859_1 nls_utf8 isofs
    nf_tables nft_ct nft_nat nft_masq nft_chain_nat
    simpledrm bochs virtio_gpu i915 nouveau
    af_packet rfkill cfg80211 mac80211 ccm cmac gcm ctr ghash_generic
    rtw89_8852au rtw89_8852bu rtw89_8851bu
    iwlwifi iwlmvm
    snd_hda_intel snd_hda_codec_generic snd_hda_codec_realtek_lib snd_hda_codec_alc262 snd_hda_codec_alc269
    snd_hda_codec_alc662 snd_hda_codec_alc880 snd_hda_codec_alc882 snd_hda_codec_conexant snd_hda_codec_idt
    snd_hda_codec_via snd_hda_codec_analog snd_hda_codec_cirrus snd_hda_codec_hdmi snd_hda_codec_atihdmi
    snd_hda_codec_intelhdmi snd_hda_codec_nvhdmi snd_usb_audio virtio_snd snd_aloop
    bluetooth btusb btintel btrtl btbcm btmtk rfcomm hidp uhid
    hid_playstation hid_sony hid_nintendo hid_microsoft
    r8152 r8153_ecm ax88179_178a asix cdc_ether cdc_ncm cdc_eem rndis_host usbnet ipheth
    mmc_block sdhci_pci sdhci_acpi rtsx_pci rtsx_pci_sdmmc rtsx_usb rtsx_usb_sdmmc
    loop dm_mod dm_crypt aes_generic aesni_intel xts sha256_generic wireguard iTCO_wdt sp5100_tco
    coretemp x86_pkg_temp_thermal"

# Drivers only the desktop edition carries, with their firmware: newer graphics, sound and
# WiFi, and laptop parts. With them the image needs a few hundred MB more memory to start,
# which a small server or virtual machine does not have.
DESKTOP="xe amdgpu
    iwlmld mt7921e mt7921u mt7925e ath10k_pci ath11k_pci ath12k
    rtw89_8852ae rtw89_8852be rtw89_8852ce rtw88_8821ce rtw88_8822ce
    ideapad_laptop thinkpad_acpi lenovo_ymc asus_nb_wmi dell_laptop hp_wmi intel_hid soc_button_array
    wacom hid_sensor_hub hid_sensor_accel_3d intel_ish_ipc amd_sfh
    snd_sof_pci_intel_apl snd_sof_pci_intel_cnl snd_sof_pci_intel_icl snd_sof_pci_intel_tgl
    snd_sof_pci_intel_mtl snd_sof_pci_intel_lnl snd_sof_pci_intel_ptl
    snd_soc_skl_hda_dsp snd_soc_sof_sdw snd_soc_dmic snd_soc_hdac_hda snd_soc_rt711 snd_soc_rt711_sdca
    snd_soc_rt715_sdca snd_soc_rt1316_sdw snd_soc_rt1318_sdw"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# kernel.lock pins every Alpine package used here: its version and the SHA-256 of the file.
# A build fails, before downloading, when Alpine's index has moved on from the lock; run
# scripts/bump-kernel.sh to move the lock on purpose. KERNEL_LOCK=off ignores the lock;
# KERNEL_BUMP=1 rewrites its entries for the packages this run used.
LOCK="$ROOT_DIR/kernel.lock"
SEEN="$WORK/lock.seen"
: > "$SEEN"
pin_version() {
    [ "${KERNEL_LOCK:-on}" = off ] && return 0
    [ "${KERNEL_BUMP:-0}" = 1 ] && return 0
    [ -f "$LOCK" ] || return 0
    pinned="$(awk -v n="$1" '$1 == n { print $2 }' "$LOCK")"
    [ -n "$pinned" ] || { echo "[kernel] $1 is not in kernel.lock: run scripts/bump-kernel.sh" >&2; exit 1; }
    [ "$pinned" = "$2" ] || {
        echo "[kernel] Alpine now has $1 $2 but kernel.lock pins $pinned." >&2
        echo "[kernel] Run scripts/bump-kernel.sh to move on, or KERNEL_LOCK=off to build with it anyway." >&2
        exit 1
    }
}
pin_file() {
    sum="$(sha256sum "$3" | cut -d' ' -f1)"
    if [ "${KERNEL_BUMP:-0}" = 1 ]; then
        echo "$1 $2 $sum" >> "$SEEN"
    elif [ "${KERNEL_LOCK:-on}" != off ] && [ -f "$LOCK" ]; then
        want="$(awk -v n="$1" '$1 == n { print $3 }' "$LOCK")"
        [ "$want" = "$sum" ] || { echo "[kernel] $1 $2 differs from kernel.lock (SHA-256 $sum, pinned $want)" >&2; exit 1; }
    fi
}
write_lock() {
    [ "${KERNEL_BUMP:-0}" = 1 ] || return 0
    {
        echo "# Alpine packages MooLux images are built from: name version sha256 (apk file)."
        echo "# Made by scripts/fetch-kernel.sh with KERNEL_BUMP=1; move it with scripts/bump-kernel.sh."
        echo "# The same list is the corresponding-source reference in THIRD_PARTY_LICENSES.md."
        { [ -f "$LOCK" ] && grep -v '^#' "$LOCK"; cat "$SEEN"; } | awk '!/^$/ { v[$1] = $0 } END { for (k in v) print v[k] }' | sort
    } > "$LOCK.new"
    mv "$LOCK.new" "$LOCK"
    echo "[kernel] kernel.lock updated ($(grep -vc '^#' "$LOCK") packages)"
}

echo "[kernel] Querying latest Alpine linux-$FLAVOR version..."
VERIFY="$ROOT_DIR/scripts/verify-apk.py"
curl -fsSL "$MIRROR/APKINDEX.tar.gz" -o "$WORK/APKINDEX.tar.gz"
# The version comes from the index only after its signature checks out.
VER="$(python3 "$VERIFY" index "$WORK/APKINDEX.tar.gz" "linux-$FLAVOR")"
pin_version "linux-$FLAVOR" "$VER"

PKG="linux-$FLAVOR-${VER}.apk"
KVER="${VER%-r*}-${VER##*-r}-$FLAVOR"
echo "[kernel] Downloading $PKG..."
curl -fL "$MIRROR/$PKG" -o "$WORK/$PKG"
python3 "$VERIFY" package "$WORK/APKINDEX.tar.gz" "linux-$FLAVOR" "$WORK/$PKG"
pin_file "linux-$FLAVOR" "$VER" "$WORK/$PKG"
echo "[kernel] Signature verified."

mkdir -p "$OUT"
echo "$VER" > "$OUT/kernel-version"
tar -xzf "$WORK/$PKG" -O boot/vmlinuz-$FLAVOR > "$OUT/bzImage" 2>/dev/null
tar -xzf "$WORK/$PKG" -O "lib/modules/$KVER/modules.dep" > "$WORK/modules.dep" 2>/dev/null

# Dependencies first, each module once.
closure() {
awk -v wanted="$1" '
    function norm(path,   n) { n = path; sub(/.*\//, "", n); sub(/\.ko.*/, "", n); gsub(/-/, "_", n); return n }
    function emit(m,   i, n, list) {
        if (m in seen) return
        seen[m] = 1
        n = split(deps[m], list, " ")
        for (i = 1; i <= n; i++) emit(list[i])
        print m
    }
    { m = $1; sub(/:$/, "", m); deps[m] = $0; sub(/^[^:]*: */, "", deps[m]); byname[norm(m)] = m }
    END { n = split(wanted, w); for (i = 1; i <= n; i++) if (w[i] in byname) emit(byname[w[i]]) }
' "$WORK/modules.dep"
}
closure "$WANTED" > "$WORK/base"
closure "$WANTED $DESKTOP" > "$WORK/order"

sed "s|^|lib/modules/$KVER/|" "$WORK/order" > "$WORK/files"
tar -xzf "$WORK/$PKG" -C "$WORK" -T "$WORK/files" 2>/dev/null

rm -rf "$OUT/modules"
mkdir -p "$OUT/modules"
# Kept compressed; modprobe unpacks them. Names use '_' as the kernel does.
awk '{ file = $1; name = file; sub(/.*\//, "", name); sub(/\.ko.*/, "", name); gsub(/-/, "_", name); print file, name }' \
    "$WORK/order" > "$WORK/names"
while read -r path name; do
    cp "$WORK/lib/modules/$KVER/$path" "$OUT/modules/$name.ko.gz"
done < "$WORK/names"
# Dependencies and device aliases, for the shipped modules only.
awk '
    function norm(path,   n) { n = path; sub(/.*\//, "", n); sub(/\.ko.*/, "", n); gsub(/-/, "_", n); return n }
    FNR == NR { shipped[$2] = 1; next }
    { m = $1; sub(/:$/, "", m); m = norm(m); if (!(m in shipped)) next
      line = m ":"; for (i = 2; i <= NF; i++) line = line " " norm($i); print line }
' "$WORK/names" "$WORK/modules.dep" > "$OUT/modules/modules.dep"
tar -xzf "$WORK/$PKG" -O "lib/modules/$KVER/modules.alias" 2>/dev/null > "$WORK/modules.alias"
awk 'FNR == NR { shipped[$2] = 1; next } $1 == "alias" && ($NF in shipped)' \
    "$WORK/names" "$WORK/modules.alias" > "$OUT/modules/modules.alias"
index="$(wc -l < "$WORK/names")"
# The modules the text-only edition leaves out (build-initramfs.sh).
awk 'FNR == NR { base[$1] = 1; next } !($1 in base) { print $2 }' "$WORK/base" "$WORK/names" > "$OUT/modules/desktop.list"

rm -rf "$OUT/firmware" "$OUT/firmware-desktop" "$OUT/test-modules"
if grep -q 'cfg80211' "$WORK/order"; then
    # Firmware for the wireless adapters, and the signed list of legal radio channels.
    # Intel: the newest file this kernel can use for each common chip, 7th gen and up.
    intel=""
    for chip in 3168-29 7265D-29 8000C-36 8265-36 9000-pu-b0-jf-b0-46 9260-th-b0-jf-b0-46 \
        cc-a0-77 QuZ-a0-hr-b0-77 QuZ-a0-jf-b0-77; do
        intel="$intel lib/firmware/*iwlwifi-$chip.ucode.zst"
    done
    for entry in "linux-firmware-rtw89:lib/firmware/rtw89/rtw885[12]*" \
        "linux-firmware-intel:$intel" \
        "linux-firmware-i915:lib/firmware/i915/kbl_dmc*" \
        "wireless-regdb:lib/firmware/regulatory.db*"; do
        name="${entry%%:*}"
        patterns="${entry#*:}"
        version="$(python3 "$VERIFY" index "$WORK/APKINDEX.tar.gz" "$name")"
        pin_version "$name" "$version"
        curl -fsSL "$MIRROR/$name-$version.apk" -o "$WORK/$name.apk"
        python3 "$VERIFY" package "$WORK/APKINDEX.tar.gz" "$name" "$WORK/$name.apk"
        pin_file "$name" "$version" "$WORK/$name.apk"
        mkdir -p "$WORK/fw"
        # The patterns are for tar, not for this shell to expand.
        set -f
        tar -xzf "$WORK/$name.apk" -C "$WORK/fw" --wildcards $patterns 2>/dev/null
        set +f
    done
    mkdir -p "$OUT/firmware"
    cp -a "$WORK/fw/lib/firmware/." "$OUT/firmware/"
    echo "[kernel] Wireless firmware: $(du -sh "$OUT/firmware" | cut -f1)"

    # For the desktop edition. Graphics firmware is taken whole: a driver that loads and
    # then misses one file leaves the screen black, which is worse than the plain
    # framebuffer it replaced.
    intel=""
    for chip in ty-a0-gf-a0-89 so-a0-gf-a0-89 so-a0-gf4-a0-89 so-a0-hr-b0-89 so-a0-jf-b0-77 \
        ma-b0-gf-a0-89 ma-b0-gf4-a0-89 ma-b0-hr-b0-89 gl-c0-fm-c0-c107 bz-b0-fm-c0-c107; do
        intel="$intel lib/firmware/*iwlwifi-$chip.ucode.zst"
    done
    # The platform settings these also ask for.
    for chip in ty-a0-gf-a0 so-a0-gf-a0 so-a0-gf4-a0 ma-b0-gf-a0 ma-b0-gf4-a0 gl-c0-fm-c0 bz-b0-fm-c0; do
        intel="$intel lib/firmware/*iwlwifi-$chip.pnvm.zst"
    done
    mkdir -p "$WORK/desktop"
    for entry in "linux-firmware-rtw89:lib/firmware/rtw89/*" \
        "linux-firmware-rtw88:lib/firmware/rtw88/rtw8821c* lib/firmware/rtw88/rtw8822[bc]*" \
        "linux-firmware-intel:$intel" \
        "linux-firmware-mediatek:lib/firmware/mediatek/*MT7961* lib/firmware/mediatek/*MT7922* lib/firmware/mediatek/mt7925/*" \
        "linux-firmware-ath10k:lib/firmware/ath10k/QCA6174/* lib/firmware/ath10k/QCA9377/* lib/firmware/ath10k/QCA988X/*" \
        "linux-firmware-ath11k:lib/firmware/ath11k/WCN6855/* lib/firmware/ath11k/QCA2066/*" \
        "linux-firmware-ath12k:lib/firmware/ath12k/WCN7850/*" \
        "linux-firmware-i915:lib/firmware/i915/*" \
        "linux-firmware-xe:lib/firmware/xe/*" \
        "linux-firmware-amdgpu:lib/firmware/amdgpu/*"; do
        name="${entry%%:*}"
        patterns="${entry#*:}"
        if [ ! -f "$WORK/$name.apk" ]; then
            version="$(python3 "$VERIFY" index "$WORK/APKINDEX.tar.gz" "$name")"
            pin_version "$name" "$version"
            curl -fsSL "$MIRROR/$name-$version.apk" -o "$WORK/$name.apk"
            python3 "$VERIFY" package "$WORK/APKINDEX.tar.gz" "$name" "$WORK/$name.apk"
            pin_file "$name" "$version" "$WORK/$name.apk"
        fi
        set -f
        tar -xzf "$WORK/$name.apk" -C "$WORK/desktop" --wildcards $patterns 2>/dev/null
        set +f
    done
    # Sound (SOF): the signed production builds and their topologies, without the developer
    # builds and debug files. Packed, as they would otherwise take 40 MB of memory.
    curl -fsSL "$COMMUNITY/APKINDEX.tar.gz" -o "$WORK/community.tar.gz"
    version="$(python3 "$VERIFY" index "$WORK/community.tar.gz" sof-firmware)"
    pin_version sof-firmware "$version"
    curl -fsSL "$COMMUNITY/sof-firmware-$version.apk" -o "$WORK/sof-firmware.apk"
    python3 "$VERIFY" package "$WORK/community.tar.gz" sof-firmware "$WORK/sof-firmware.apk"
    pin_file sof-firmware "$version" "$WORK/sof-firmware.apk"
    mkdir -p "$WORK/sof"
    tar -xzf "$WORK/sof-firmware.apk" -C "$WORK/sof" --exclude='*/community' --exclude='*/community/*' \
        --exclude='*.ldc' --exclude='*/sof-ipc4-lib/*' --exclude='*.llext' lib/firmware 2>/dev/null
    if command -v zstd >/dev/null 2>&1; then
        find "$WORK/sof" -type f -exec zstd -q -19 --rm {} +
        # A link to a packed file is renamed with it; a link to a folder stays.
        find "$WORK/sof" -type l | while read -r link; do
            [ -d "$link" ] && continue
            ln -s "$(readlink "$link").zst" "$link.zst"
            rm "$link"
        done
    fi
    cp -a "$WORK/sof/lib/firmware/." "$WORK/desktop/lib/firmware/"
    # A link whose target was not taken would only fail later, at load time.
    find "$WORK/desktop" -xtype l -delete
    mkdir -p "$OUT/firmware-desktop"
    cp -a "$WORK/desktop/lib/firmware/." "$OUT/firmware-desktop/"
    echo "[kernel] Desktop firmware: $(du -sh "$OUT/firmware-desktop" | cut -f1)"
    # A simulated radio for the tests only; never part of the system image.
    hwsim="$(grep '/mac80211_hwsim\.ko' "$WORK/modules.dep" | head -n 1 | cut -d: -f1)"
    if [ -n "$hwsim" ]; then
        mkdir -p "$OUT/test-modules"
        tar -xzf "$WORK/$PKG" -O "lib/modules/$KVER/$hwsim" 2>/dev/null \
            > "$OUT/test-modules/mac80211_hwsim.ko.gz"
        echo "mac80211_hwsim: mac80211 cfg80211 rfkill" > "$OUT/test-modules/modules.dep"
    fi
fi
if grep -q 'btusb' "$WORK/order"; then
    # Bluetooth firmware for the common USB adapters. Intel: the chips of the WiFi list
    # above (3168/7265, 8260, 8265, 9260/9560, AX200, AX201); some names are links to
    # others, which come along. Realtek: the usual USB dongles and WiFi combo chips.
    intel=""
    for f in ibt-hw-37.7 ibt-hw-37.8 ibt-11-5 ibt-12-16 ibt-17-16-1 ibt-18-16-1 ibt-19-* ibt-20-0-3 ibt-20-1-3; do
        intel="$intel lib/firmware/intel/$f.*"
    done
    intel="$intel lib/firmware/intel/ibt-0040-0041.ddc.zst"
    realtek=""
    for chip in 8723b 8723d 8761b 8761bu 8821a 8821c 8822b 8822cu 8851bu 8852au 8852bu 8852cu; do
        realtek="$realtek lib/firmware/rtl_bt/rtl${chip}_fw.bin.zst lib/firmware/rtl_bt/rtl${chip}_config.bin.zst"
    done
    # The target of the rtl8723b config link (the other links point inside this list).
    realtek="$realtek lib/firmware/rtl_bt/rtl8723bs_config.bin.zst"
    mkdir -p "$WORK/btfw"
    for entry in "linux-firmware-intel:$intel" "linux-firmware-rtl_bt:$realtek"; do
        name="${entry%%:*}"
        patterns="${entry#*:}"
        if [ ! -f "$WORK/$name.apk" ]; then
            version="$(python3 "$VERIFY" index "$WORK/APKINDEX.tar.gz" "$name")"
            pin_version "$name" "$version"
            curl -fsSL "$MIRROR/$name-$version.apk" -o "$WORK/$name.apk"
            python3 "$VERIFY" package "$WORK/APKINDEX.tar.gz" "$name" "$WORK/$name.apk"
            pin_file "$name" "$version" "$WORK/$name.apk"
        fi
        set -f
        tar -xzf "$WORK/$name.apk" -C "$WORK/btfw" --wildcards $patterns 2>/dev/null
        set +f
    done
    # A link whose target was not taken would only fail later, at load time.
    find "$WORK/btfw" -xtype l -delete
    mkdir -p "$OUT/firmware"
    cp -a "$WORK/btfw/lib/firmware/." "$OUT/firmware/"
    echo "[kernel] Bluetooth firmware: $(du -sh "$WORK/btfw" | cut -f1)"
    # AX210, AX211 and newer, for the desktop edition.
    if [ -f "$WORK/linux-firmware-intel.apk" ] && [ -d "$OUT/firmware-desktop" ]; then
        set -f
        tar -xzf "$WORK/linux-firmware-intel.apk" -C "$OUT/firmware-desktop" --strip-components=2 --wildcards \
            'lib/firmware/intel/ibt-0040-*' 'lib/firmware/intel/ibt-0041-*' 'lib/firmware/intel/ibt-0093-*' \
            'lib/firmware/intel/ibt-1040-*' 'lib/firmware/intel/ibt-0180-*' 2>/dev/null
        set +f
        find "$OUT/firmware-desktop" -xtype l -delete
    fi
fi

write_lock
echo "[kernel] Done: $OUT/bzImage ($(du -h "$OUT/bzImage" | cut -f1)), $index modules ($(du -sh "$OUT/modules" | cut -f1))"
