# firecracker-fake

A from-scratch, Firecracker-style MicroVM monitor. See [docs/DESIGN.md](docs/DESIGN.md).

## Stage 1 on macOS Apple Silicon (Hypervisor.framework)

macOS has no KVM, so the macOS/arm64 port talks to Hypervisor.framework (HVF).
Stage 1 maps one 16 KiB RAM page, runs a hand-assembled AArch64 guest that
prints a string through an unmapped MMIO "UART" (decoded from data aborts),
then exits with `HVC #0`.

Requirements: Apple Silicon Mac, Rust toolchain, Xcode command line tools.

```sh
./scripts/run-macos.sh
```

The script builds, ad-hoc signs the binary with the
`com.apple.security.hypervisor` entitlement (`hvf.entitlements`) and runs it.

Expected output:

```
Hello from arm64 guest!
[vmm] guest exited via HVC #0
```

Unit tests for the guest instruction encoders run on any platform: `cargo test`.

Status: the HVF code has been type-checked for `aarch64-apple-darwin`, but not
yet run on real hardware. Please report the output of the first run.

## Next stages (arm64)

PL011 UART -> FDT + Linux `Image` boot (`x0` = FDT, EL1, MMU off) -> GICv3
(`hv_gic_create` on macOS 15+) and virtual timer -> virtio-mmio + virtio-blk ->
PSCI (`CPU_ON`, `SYSTEM_OFF`) -> multi-vCPU.
