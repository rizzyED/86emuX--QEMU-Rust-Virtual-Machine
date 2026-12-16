#!/bin/sh
# Builds a tiny bootable x86_64 Linux ISO for the end-to-end tests (Ubuntu/Debian host).
# Needs: linux-image, busybox-static, isolinux, syslinux-common, xorriso, cpio, kmod
set -eu
out=$(realpath -m "${1:?usage: make_test_iso.sh OUT.iso}")
# The newest installed kernel that also has the display driver we need.
kver=$(for d in /lib/modules/*; do
    k=${d##*/}
    [ -f "/boot/vmlinuz-$k" ] && modprobe -S "$k" --show-depends virtio_gpu >/dev/null 2>&1 && echo "$k"
done | sort -V | tail -1)
[ -n "$kver" ] || { echo "Install linux-image-virtual first." >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/root/bin" "$work/root/dev" "$work/root/proc" "$work/root/sys" "$work/root/mod" "$work/iso/boot/isolinux"
cp "$(command -v busybox)" "$work/root/bin/busybox"
modprobe -S "$kver" --show-depends virtio_gpu | awk '$1=="insmod"{print $2}' > "$work/deps"
: > "$work/root/mod/order"
while read -r m; do
    name=$(basename "$m" | sed 's/\.ko.*//')
    case "$m" in
        *.zst) zstd -dqc "$m" > "$work/root/mod/$name.ko" ;;
        *) cp "$m" "$work/root/mod/$name.ko" ;;
    esac
    echo "$name" >> "$work/root/mod/order"
done < "$work/deps"
cat > "$work/root/init" <<'I'
#!/bin/busybox sh
/bin/busybox --install -s /bin
export PATH=/bin
mount -t devtmpfs dev /dev; mount -t proc proc /proc; mount -t sysfs sys /sys
while read -r m; do insmod /mod/$m.ko; done < /mod/order
mkdir -p /etc/acpi/PWRF /var/log /var/run
printf '#!/bin/sh\npoweroff -f\n' > /etc/acpi/PWRF/00000080; chmod +x /etc/acpi/PWRF/00000080
acpid
echo "86emuX test system ready"
echo BOOTED | dd of=/dev/vda conv=notrunc 2>/dev/null; sync
exec setsid cttyhack sh
I
chmod +x "$work/root/init"
(cd "$work/root" && find . | cpio -o -H newc --quiet | gzip -1) > "$work/iso/boot/initrd.gz"
cp "/boot/vmlinuz-$kver" "$work/iso/boot/vmlinuz"
cp /usr/lib/ISOLINUX/isolinux.bin /usr/lib/syslinux/modules/bios/ldlinux.c32 "$work/iso/boot/isolinux/"
cat > "$work/iso/boot/isolinux/isolinux.cfg" <<'C'
DEFAULT t
LABEL t
  KERNEL /boot/vmlinuz
  APPEND initrd=/boot/initrd.gz console=tty0 mitigations=off
C
xorriso -as mkisofs -quiet -V EMUXTEST -o "$out" -b boot/isolinux/isolinux.bin -c boot/isolinux/boot.cat \
    -no-emul-boot -boot-load-size 4 -boot-info-table "$work/iso"
echo "$out"
