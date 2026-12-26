# Performance

Measurements behind the QEMU defaults Jellybean picks. All numbers come from one host:
**Apple M5 Max (18 cores, 64 GB), macOS 27, QEMU 11.2.0 (Homebrew)**. They are
wall-clock times, so expect a few percent of noise; each is the median of three runs
unless noted.

## Summary: what Jellybean uses

| Setting | Default | Why |
|---|---|---|
| TCG threading | `-accel tcg,thread=multi` | 12 % faster boot than single-threaded |
| TCG translation cache | QEMU default | `tb-size` 256 MiB–2 GiB made no difference |
| x86 CPU under TCG ("Best available") | `qemu64,+ssse3,+sse4.1,+sse4.2,+popcnt,+3dnowprefetch` | x86-64-v2, ~15 % faster boot than `max` |
| x86 CPU under TCG for Windows presets | `max` | compatibility first |
| ARM CPU under TCG (x86 Linux hosts) | `neoverse-n1` | `max` stalls in Ubuntu's edk2; see [Linux host](#linux-host-x86_64) |
| CPU on the hypervisor | `host` | the host's own CPU (hvf on macOS, KVM on Linux) |
| Disk cache | writeback (QEMU default) | ~2× faster writes than `cache=none`; flushes honoured |
| Disk AIO | threads (QEMU default) | the only engine on macOS |
| VirtIO disks | one `iothread` each | +65 % random reads, +43 % random writes |

## x86 guests under emulation (TCG)

**Benchmark:** the Alpine 3.25.1 "virt" x86_64 live ISO, from QEMU start to the
`login:` prompt on the serial console. UEFI firmware, 2 cores, 1 GiB, q35, no network,
headless. Reproduce with:

```sh
scripts/fetch-test-images.sh
cargo test --release -p jellybean-core --test bench_tcg -- --ignored --nocapture
```

| Variant | `-accel` | `-cpu` | Median | Min | Max |
|---|---|---|---|---|---|
| single-threaded TCG | `tcg,thread=single` | `max` | 12.3 s | 12.2 s | 12.3 s |
| **before** (M2–M6 default) | `tcg,thread=multi` | `max` | 10.8–11.3 s | 10.8 s | 11.5 s |
| translation cache 256 MiB | `tcg,thread=multi,tb-size=256` | `max` | 11.0 s | 10.9 s | 11.2 s |
| translation cache 2 GiB | `tcg,thread=multi,tb-size=2048` | `max` | 11.0 s | 10.8 s | 11.2 s |
| `max` without 5-level paging | `tcg,thread=multi` | `max,-la57` | 10.9 s | 10.8 s | 11.1 s |
| `max` without AVX | `tcg,thread=multi` | `max,-avx,-avx2,-avx512f` | 11.1 s | 11.0 s | 11.2 s |
| 4 cores | `tcg,thread=multi` | `max` | 11.1 s | 10.8 s | 11.2 s |
| Haswell | `tcg,thread=multi` | `Haswell-v4` | 13.9 s | 13.9 s | 14.8 s |
| Skylake | `tcg,thread=multi` | `Skylake-Client-v4` | 13.9 s | 13.7 s | 13.9 s |
| Nehalem | `tcg,thread=multi` | `Nehalem-v2` | 12.4 s | 12.2 s | 12.6 s |
| basic x86-64 (v1) | `tcg,thread=multi` | `qemu64` | 9.7 s | 9.5 s | 9.8 s |
| **after**: x86-64-v2 on qemu64 | `tcg,thread=multi` | `qemu64,+ssse3,+sse4.1,+sse4.2,+popcnt,+3dnowprefetch` | **9.5 s** | 9.4 s | 9.6 s |

What this means for the defaults:

- **Multi-threaded TCG** (`thread=multi`, one host thread per guest core) stays on: it
  is 12 % faster than single-threaded even for a 2-core boot.
- **Translation cache size** (`tb-size`) makes no measurable difference: QEMU's
  default is kept.
- **CPU model**: "Best available" (`host` in `vm.toml`) for an x86 guest under TCG is
  now `qemu64` with the x86-64-v2 features (SSSE3, SSE4.1/4.2, POPCNT) and PrefetchW,
  which Windows 10/11 and current Linux distributions require. It boots **about 15 %
  faster than `max`**. Named Intel models are slower still, and also print warnings
  about features TCG cannot emulate (PCID, TSC deadline, …).
- `max` remains a choice ("Every feature (max)") for software that needs AVX and
  newer instructions. The Windows presets use it, for compatibility.
- More cores barely shorten a boot (it is mostly serial), but they help a busy guest.

## Linux host (x86_64)

Host: **Intel Core i7-6700HQ (4 cores, 8 threads), Ubuntu 26.04.1 LTS, QEMU 10.2.1
(Ubuntu package), firmware from the `ovmf` / `qemu-efi-aarch64` packages**. Single runs,
from QEMU start to Alpine 3.25.1's `login:` prompt (the boot tests in
`crates/jellybean-core/tests/boot_alpine.rs` and `m4_flow.rs`), 2 cores, 1 GiB, TCG.

| Guest | `-cpu` | Login prompt |
|---|---|---|
| ARM (aarch64) | `max` | none within 120 s: stuck after the edk2 banner |
| ARM | `max,pauth-impdef=on` | none within 110 s |
| ARM | `max,sve=off,sme=off,pauth-impdef=on` | none within 120 s |
| ARM | `cortex-a72` | < 90 s |
| ARM | `neoverse-n1` (default) | 36–38 s |
| x86_64 | `qemu64,+ssse3,…` (default) | 30 s |

KVM numbers for x86 guests are still to come (the measuring user was not in the `kvm`
group yet).

## Disk I/O

**Benchmark:** fio 3.x inside the Alpine 3.25.1 aarch64 live system (hvf, 4 cores,
2 GiB), against the raw VirtIO disk (`/dev/vda`, a fresh 4 GiB qcow2 in the bundle on
the Mac's internal SSD), `--direct=1 --ioengine=libaio`, 15 s per job, one run each.
Reproduce with (needs internet in the guest to install fio):

```sh
scripts/fetch-test-images.sh
cargo test --release -p jellybean-core --test bench_disk -- --ignored --nocapture
```

| Variant | seq write 1M (QD 8) | seq read 1M (QD 8) | rand read 4k (QD 32) | rand write 4k (QD 32) |
|---|---|---|---|---|
| writeback (QEMU default, **before**) | 45.0 GiB/s | 34.9 GiB/s | 146k IOPS | 139k IOPS |
| `cache=none` (`cache.direct=on`) | 12.0 GiB/s | 24.3 GiB/s | 145k IOPS | 70k IOPS |
| writeback + iothread (**after**) | 44.3 GiB/s | 36.7 GiB/s | **240k IOPS** | **198k IOPS** |
| `cache=none` + iothread | 12.0 GiB/s | 31.4 GiB/s | 228k IOPS | 75k IOPS |

The sequential numbers are far above what the SSD can do: with writeback, they measure
the Mac's page cache, and a fresh qcow2 reads its unwritten clusters as zeros. They are
useful only to compare the variants.

What this means for the defaults:

- **Cache mode** stays QEMU's default, **writeback** through the host page cache. Guest
  flushes are still honoured (data the guest syncs reaches the disk), and it is about
  2× faster for writes than `cache=none`, which on macOS means `F_NOCACHE`.
- **AIO**: QEMU's thread pool (`aio=threads`) is the only engine on macOS (there is no
  Linux AIO or io_uring), so it stays.
- **iothread per VirtIO disk**: each `virtio-blk-pci` disk now gets its own
  `-object iothread`. Random 4k I/O is **65 % faster for reads and 43 % for writes**,
  because it no longer waits for QEMU's main loop. Snapshots, cloning and booting were
  re-checked with it (`supervisor_real`, `m4_flow` tests). NVMe and SATA disks cannot
  use iothreads in QEMU, so the Windows presets don't benefit until their disk is
  switched to VirtIO (which needs the virtio-win drivers).
