# R OS — construction, image ISO UEFI et exécution dans QEMU/KVM.
#
#   make          noyau + ISO
#   make run      démarre dans QEMU (sortie série dans le terminal)
#   make test     démarre, vérifie « RCORE: phase2 OK », quitte (code 0 = succès)
#   make gdb      QEMU en pause, en attente de GDB sur :1234

CARGO        ?= $(HOME)/.cargo/bin/cargo
LIMINE_BRANCH := v11.x-binary
OVMF_CODE    := /usr/share/OVMF/OVMF_CODE_4M.fd
OVMF_VARS    := /usr/share/OVMF/OVMF_VARS_4M.fd

KERNEL       := kernel/target/x86_64-unknown-none/release/rcore
KERNEL_TEST  := kernel/target-test/x86_64-unknown-none/release/rcore
B            := build

KVM := $(shell [ -w /dev/kvm ] && echo "-enable-kvm -cpu host,+tsc-deadline" || echo "-cpu max")
QEMU_BASE = qemu-system-x86_64 -M q35 -m 512M -smp 4 $(KVM) -no-reboot \
	-drive if=pflash,unit=0,format=raw,file=$(OVMF_CODE),readonly=on \
	-drive if=pflash,unit=1,format=raw,file=$(B)/ovmf_vars.fd

.PHONY: all userland kernel kernel-test run test test-esp test-gui gdb esp-install boot-once esp-uninstall clean distclean

all: $(B)/ros.iso

# Programmes utilisateur (Rust, ring 3), intégrés ensuite dans le noyau.
userland:
	@[ -f secrets/authorized_keys ] || { mkdir -p secrets && touch secrets/authorized_keys; echo "secrets/authorized_keys vide : personne ne pourra se connecter en SSH"; }
	cd userland && $(CARGO) build --release
	cd navigateur && $(CARGO) build --release
	cd moteur-js && $(CARGO) build --release

kernel: userland
	cd kernel && $(CARGO) build --release

limine/BOOTX64.EFI:
	rm -rf limine
	git clone --depth=1 --branch=$(LIMINE_BRANCH) https://github.com/limine-bootloader/limine.git limine

# $(1) = noyau, $(2) = ISO de sortie, $(3) = dossier de travail
define mkiso
	rm -rf $(3) && mkdir -p $(3)/boot/limine $(3)/EFI/BOOT
	cp $(1) $(3)/boot/rcore
	cp boot/limine.conf limine/limine-uefi-cd.bin $(3)/boot/limine/
	cp limine/BOOTX64.EFI $(3)/EFI/BOOT/
	xorriso -as mkisofs -R -r -J --efi-boot boot/limine/limine-uefi-cd.bin \
		-efi-boot-part --efi-boot-image --protective-msdos-label \
		$(3) -o $(2) 2>/dev/null
endef

$(B)/ros.iso: kernel limine/BOOTX64.EFI
	mkdir -p $(B)
	$(call mkiso,$(KERNEL),$@,$(B)/iso_root)

kernel-test: userland
	cd kernel && $(CARGO) build --release --features qemu-exit --target-dir target-test

$(B)/ros-test.iso: kernel-test limine/BOOTX64.EFI
	mkdir -p $(B)
	$(call mkiso,$(KERNEL_TEST),$@,$(B)/iso_test)

# Variables UEFI neuves à chaque lancement (les tests ne doivent pas s'influencer).
# ISO de démonstration graphique (ligne de commande « gui »)
$(B)/ros-gui.iso: kernel limine/BOOTX64.EFI
	mkdir -p $(B)
	sed 's/cmdline: shell/cmdline: gui/' boot/limine.conf > $(B)/limine-gui.conf
	rm -rf $(B)/iso_gui && mkdir -p $(B)/iso_gui/boot/limine $(B)/iso_gui/EFI/BOOT
	cp $(KERNEL) $(B)/iso_gui/boot/rcore
	cp $(B)/limine-gui.conf $(B)/iso_gui/boot/limine/limine.conf
	cp limine/limine-uefi-cd.bin $(B)/iso_gui/boot/limine/
	cp limine/BOOTX64.EFI $(B)/iso_gui/EFI/BOOT/
	xorriso -as mkisofs -R -r -J --efi-boot boot/limine/limine-uefi-cd.bin \
		-efi-boot-part --efi-boot-image --protective-msdos-label \
		$(B)/iso_gui -o $@ 2>/dev/null

test-gui: $(B)/ros-gui.iso $(B)/ovmf_vars.fd
	@scripts/test-gui.sh "$(QEMU_BASE)"

$(B)/ovmf_vars.fd: FORCE
	mkdir -p $(B) && cp $(OVMF_VARS) $@

FORCE:

run: $(B)/ros.iso $(B)/ovmf_vars.fd
	$(QEMU_BASE) -cdrom $(B)/ros.iso -serial stdio -display none

gdb: $(B)/ros.iso $(B)/ovmf_vars.fd
	$(QEMU_BASE) -cdrom $(B)/ros.iso -serial stdio -display none -s -S

# Disque SATA de test (64 Mio, table GPT à 2 partitions) pour le pilote AHCI.
$(B)/disk.img:
	mkdir -p $(B) && truncate -s 64M $@
	printf 'label: gpt\nsize=16M, name="systeme"\nname="donnees"\n' | sfdisk -q $@

test: $(B)/ros-test.iso $(B)/ovmf_vars.fd $(B)/disk.img
	@scripts/test.sh "$(QEMU_BASE) -cdrom $(B)/ros-test.iso -serial stdio -display none \
		-drive file=$(B)/disk.img,if=none,id=d0,format=raw -device ide-hd,drive=d0,bus=ide.0 \
		-device qemu-xhci,id=xhci -monitor unix:$(B)/monitor.sock,server,nowait \
		-device isa-debug-exit,iobase=0xf4,iosize=0x04"

test-esp: kernel limine/BOOTX64.EFI $(B)/ovmf_vars.fd
	@scripts/test-esp.sh "$(QEMU_BASE)"

# ---- Machine réelle (partition EFI du disque, Debian reste par défaut) ----
esp-install: kernel limine/BOOTX64.EFI
	scripts/esp-install.sh

boot-once:
	scripts/boot-once.sh

esp-uninstall:
	scripts/esp-uninstall.sh

clean:
	rm -rf $(B) kernel/target kernel/target-test userland/target navigateur/target moteur-js/target

distclean: clean
	rm -rf limine
