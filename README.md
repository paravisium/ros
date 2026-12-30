# R OS

An independent operating system (not Linux, not POSIX) written from scratch in Rust `no_std` for **x86_64 UEFI**.
It includes its own kernel (**Rcore**), strict capability-based isolation, a graphical desktop, productivity apps, and a web browser with an isolated JavaScript engine.

Developed and tested in QEMU/KVM and on real hardware (Intel N95 mini-PC, 4 cores, 8 GiB RAM).

![R OS Desktop](docs/screenshots/desktop.png)

## Screenshots

| Calculator | Notes (on RFS) |
| :---: | :---: |
| ![Calculator](docs/screenshots/calculator.png) | ![Notes](docs/screenshots/notes.png) |

| Isolated Browser (HTTPS, no cookies, no JavaScript by default) |
| :---: |
| ![Browser showing DuckDuckGo Lite](docs/screenshots/browser.png) |

## Features

### Kernel (Rcore)
- **Boot & architecture**: UEFI boot via Limine (protocol implemented in `kernel/src/limine.rs`), 4-core SMP, per-core GDT/TSS, dedicated IST stacks (`#DF`, NMI, `#MC`).
- **Memory & protections**: O(1) physical page allocator, 4-level paging (2 MiB HHDM, W^X, NX, global pages), SMEP, SMAP, UMIP, and `CR0.WP`.
- **Scheduler & isolation**: x2APIC + 1 kHz TSC-deadline timer, preemptive multi-core scheduler (~46 ns context switch on N95), ring 3 userspace (`syscall`/`sysret` in ~88 ns), per-process address spaces.
- **Capabilities & IPC**: per-task handle table checked on every syscall, synchronous IPC (~914 ns across address spaces, cross-core IPI wakeup), explicit FPU/SSE/AVX capability (`XSAVEOPT`). A fault in ring 3 terminates only the offending task.

### Hardware & Storage
- **PCI & storage**: PCI enumeration, SATA AHCI driver (DMA, GPT, ~530 MB/s sequential on N95 SSD), and persistent **RFS** filesystem.
- **Peripherals**: USB xHCI controller, HID keyboard and mouse with hotplug support, CMOS real-time clock.
- **Networking**: Realtek RTL8168/8111H NIC driver, Ethernet, ARP, IPv4, ICMP (ping), UDP, DNS resolver, and TCP stack.

### Desktop & Applications
- **Graphical compositor**: each window runs in an isolated ring 3 process communicating through shared memory and a non-blocking event ring. 1920×1080 software rendering with pre-rendered fonts (Inter and JetBrains Mono), menu bar, and Dock.
- **Terminal**: system commands (`help`, `version`, `mem`, `cpu`, `tasks`, `services`, `disk`, `net`, `uptime`, `ls`, `cat`, `write`, `rm`, `reboot`).
- **System Monitor**: per-core CPU load, memory usage, and live isolated process list.
- **Notes**: persistent UTF-8 text editor on RFS (open, save, find, undo/redo with `Ctrl+Z` / `Ctrl+Y`).
- **Calculator**: arithmetic, percentage, memory (`MC`, `MR`, `M+`, `M−`), and keyboard input.

### Web Browser & Isolated JavaScript
- **Rendering & networking**: HTTP/1.1, **TLS 1.3** with certificate verification, custom HTML/CSS engine, PNG/JPEG/GIF/BMP image decoding, integrated DuckDuckGo Lite search from the address bar.
- **Privacy & sandboxing**: no cookies; JavaScript (**Boa**, in Rust) is disabled by default and enabled per-site. It runs in a dedicated process (`js-engine`) whose only capability is a shared memory region with the browser — no network, files, screen, or input access (`fetch`, `XMLHttpRequest`, and `WebSocket` are blocked).

### Remote Access
- **SSH-2**: `curve25519-sha256` (`kex-strict`), `ssh-ed25519`, `chacha20-poly1305@openssh.com`, public-key authentication only.
- **Remote desktop (VNC)**: RFB 3.3–3.8 server accessible only through an SSH tunnel (`-L 5900:localhost:5900`), raw and Hextile encodings, keyboard/mouse injection.

## Build and Run

Requirements: `rustup` (nightly), `qemu-system-x86`, `ovmf`, `xorriso`, `git`, `make`. Limine is fetched automatically on the first build.

```bash
make            # build kernel, userspace, and generate build/ros.iso
make run        # boot in QEMU/KVM in serial mode (Ctrl-A X to quit)
make test       # run automated test suite in QEMU/KVM
make test-gui   # boot the graphical desktop in QEMU and capture screenshots
make gdb        # start QEMU paused waiting for GDB on :1234
```

### Booting on Real Hardware (UEFI)

```bash
make esp-install   # install R OS on the EFI partition without changing the default OS
make boot-once     # schedule a one-time boot (UEFI BootNext) and reboot
make esp-uninstall # remove the R OS UEFI boot entry
```

## Repository Layout

```text
kernel/       Rcore kernel in Rust no_std (boot, memory, scheduler, capabilities, drivers, net)
userland/     Desktop compositor, terminal, system monitor, Notes, Calculator, SSH/VNC server
navigateur/   Isolated web browser (HTTP/TLS 1.3, DOM, CSS, layout, image decoder)
moteur-js/    Isolated JavaScript engine (Boa) built for the minimal R OS target
boot/         Limine configurations (QEMU and EFI partition)
scripts/      QEMU/KVM test scripts, UEFI install, and RFS setup
tools/        Development utilities, test harnesses, and VNC screenshot tool
docs/         Screenshots and documentation
```

## Roadmap

- USB hub support
- WebP/SVG decoding and improved CSS layout in the browser
- DNS-over-HTTPS
- TCP stack hardening for server workloads

## License

Dual-licensed under either **MIT** ([LICENSE-MIT](LICENSE-MIT)) or **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)), at your option.

The Inter and JetBrains Mono fonts are distributed under the SIL Open Font License 1.1 ([userland/polices/LICENCES.md](userland/polices/LICENCES.md)).
