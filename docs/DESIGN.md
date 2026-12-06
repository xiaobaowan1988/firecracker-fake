# 从 0 开始设计类 Firecracker 的 VMM（修订版）

目标：做一个围绕**极简设备模型、直接内核引导、低内存开销、强安全隔离**的 MicroVM 监控器（VMM），而不是 QEMU 式的全功能虚拟化软件。

> 运行环境提醒：KVM 相关代码需要 `/dev/kvm`。纯容器环境通常没有，只能编译；运行验证需要裸金属机或开启嵌套虚拟化的云主机。

---

## 一、核心设计原则

* **砍掉固件与总线**：不要 BIOS/UEFI、GRUB、PCI。直接把内核加载进客户机内存并跳转入口。
* **极简设备模型**：只保留串口、i8042（仅用于复位/关机）、`virtio-blk`、`virtio-net`、`virtio-vsock`、`virtio-rng`、`virtio-balloon`，通过 `virtio-mmio` 挂载。
* **内存安全与进程隔离**：Rust 编写；一个 MicroVM 对应一个宿主进程；Jailer（namespace、cgroups、chroot、seccomp）纵深防御。
* **威胁模型**：guest 完全不可信。VMM 的所有 guest 输入（I/O 端口、MMIO、virtqueue 描述符、guest 内存内容）都按恶意输入处理。

---

## 二、子系统划分

| 模块 | 职责 | 关键机制 |
| :--- | :--- | :--- |
| KVM 交互层 | VM/vCPU 生命周期、VM-Exit 分发 | `/dev/kvm`、`KVM_RUN`、`kvm_run` mmap |
| 内存管理 | GPA↔HVA 映射、内存空洞、脏页跟踪 | `mmap(MAP_NORESERVE)`、`KVM_SET_USER_MEMORY_REGION` |
| 内核加载器 | 解析内核、构造启动参数、初始化 vCPU | ELF/bzImage、`boot_params`（x86）/ FDT（ARM64） |
| 设备模拟层 | 串口、i8042、virtio 设备、中断注入 | virtqueue、`ioeventfd`、`irqfd` |
| 事件循环与管控面 | 异步 I/O、定时器、REST API | `epoll`、Unix socket |
| 沙箱（Jailer） | 缩小 VMM 进程权限 | `seccomp-BPF`、`pivot_root`、cgroups v2、netns |

建议的 crate 划分：`kvm`、`memory`、`loader`、`devices`、`vmm`（组装与事件循环）、`api`、`jailer`、`seccomp`。

---

## 三、分阶段实现路径

### 阶段 1：最小 KVM 循环（Hello World VM）
1. 打开 `/dev/kvm`；用 `KVM_GET_API_VERSION` 检查版本为 12，用 `KVM_CHECK_EXTENSION` 检查所需能力。
2. `KVM_CREATE_VM`，`KVM_CREATE_VCPU`。
3. `KVM_GET_VCPU_MMAP_SIZE`，并 `mmap` vCPU fd 得到 `kvm_run` 结构（读 `KVM_EXIT_IO` 数据必需）。
4. `mmap` 一块匿名内存，`KVM_SET_USER_MEMORY_REGION` 注册。
5. 写入 16 位实模式机器码（向端口 `0x3f8` 输出字符，然后 `hlt`），设置 `CS.base=0`、`RIP=0x1000` 等寄存器。
6. 循环 `KVM_RUN`，处理 `KVM_EXIT_IO`、`KVM_EXIT_HLT`。

**验收**：宿主机终端打印客户机输出的字符，并正常捕获 HLT。

### 阶段 2：直接引导 Linux 内核（无 BIOS）
1. **创建顺序**：`KVM_CREATE_VM` → `KVM_SET_TSS_ADDR` / identity map（Intel）→ `KVM_CREATE_IRQCHIP` → `KVM_CREATE_PIT2` → **之后**才 `KVM_CREATE_VCPU`。
2. **内存布局**：低端放 GDT、页表、`boot_params`、cmdline；内核加载到 `0x100000`。客户机内存超过 3 GiB 时，需要为 `0xC0000000–0x100000000` 设备空洞留出位置，超出部分重映射到 4 GiB 以上，并在 `e820` 中如实切分。
3. **加载内核**：解析 `vmlinux` 的 `PT_LOAD` 段拷入客户机内存（也可用 `linux-loader` 支持 bzImage）。
4. **启动协议**：填充 `boot_params`（`e820`、cmdline 指针、setup header），建立 4 级页表和 GDT，直接进入 64 位长模式，`RSI` 指向 `boot_params`。
5. **CPUID**：`KVM_GET_SUPPORTED_CPUID` 取值，修改拓扑/核数/需要隐藏的特性后 `KVM_SET_CPUID2`。
6. **vCPU 初始状态**：`KVM_SET_MSRS`（如 `MISC_ENABLE`）、FPU、LAPIC 的 LINT0（ExtINT）/LINT1（NMI）。
7. **串口**：实现 8250（`0x3f8`，IRQ4），包含 THRE 中断和 FIFO/LSR 语义；建议直接用 `vm-superio`。
8. **推荐 cmdline**：`console=ttyS0 reboot=k panic=1 pci=off 8250.nr_uarts=1 i8042.noaux nomodules random.trust_cpu=on`。

**验收**：终端输出内核启动日志，直到因无根文件系统而 `Kernel panic - not syncing: VFS: Unable to mount root fs`。

### 阶段 3：事件循环、virtio-mmio 与根文件系统
1. **先建事件循环**（`epoll` 或 `event-manager`），因为 `ioeventfd`/`irqfd` 需要它。
2. **MMIO 总线**：在设备空洞内划出区域（如 `0xd0000000` 起），`KVM_EXIT_MMIO` 路由到对应设备。
3. **virtqueue**：实现 split virtqueue；协议使用 virtio 1.0+（必须协商 `VIRTIO_F_VERSION_1`）。`ioeventfd` 绑定 `QueueNotify` 寄存器（偏移 `0x50`），`irqfd` 绑定 GSI；先更新 `InterruptStatus` 再触发中断。
4. **`virtio-blk`**：后端为 ext4 镜像文件。cmdline 追加 `virtio_mmio.device=<size>@<base>:<irq>` 和 `root=/dev/vda rw`（内核需开启 `CONFIG_VIRTIO_MMIO_CMDLINE_DEVICES`；也可改用 ACPI/FDT 描述）。
5. **解析加固**：校验描述符链长度、环路；所有 guest 地址经 `vm-memory` 做越界检查；描述符内容先拷贝再使用，避免 TOCTOU。

**验收**：内核挂载根文件系统，进入 `/bin/sh`。

### 阶段 4：平台完整性与多 vCPU
1. **MP table 或 ACPI**：x86 内核据此发现 CPU 和 IOAPIC，SMP 与 IOAPIC 中断路由依赖它（Firecracker 早期用 MP table，新版用 ACPI）。
2. **i8042**：实现 `0x64` 端口复位命令，使 guest 的 `reboot`/`poweroff`（`reboot=k`）能正确结束 VM。
3. **多 vCPU**：每个 vCPU 一个线程；用信号加 `immediate_exit` 把线程踢出 `KVM_RUN`，用于暂停、快照、关机。

**验收**：多核 guest 正常启动，`reboot`/`poweroff` 能让 VMM 退出。

### 阶段 5：网络与管控面
1. **`virtio-net`**：宿主机 TAP 设备，TX 写入 TAP，TAP 收包注入 RX virtqueue。
2. **REST API**：Unix socket，`PUT /machine-config`、`/drives`、`/network-interfaces`、`/actions`。限制请求体大小，设置 socket 权限，仅在 VM 启动前允许配置变更。
3. **其他设备**：`virtio-rng`、`virtio-balloon`（低内存开销的关键）、`virtio-vsock`。

**验收**：VM 内配置 IP 后能与宿主机互通；可经 API 启动与关闭。

### 阶段 6：生产级加固
* **I/O 限流**：在 blk 和 net 路径上用令牌桶限制带宽与 IOPS。
* **Jailer**：独立启动器完成 netns、cgroups、`mknod`（`/dev/kvm`、`/dev/net/tun`）、`pivot_root`/chroot、降权到非特权 UID/GID、丢弃 capabilities、`PR_SET_NO_NEW_PRIVS`，再 `exec` VMM。
* **seccomp**：在 vCPU 线程启动、guest 运行之前加载；按线程分别设置白名单（API 线程、VMM 线程、vCPU 线程）。
* **侧信道缓解**：关闭 SMT，提供 CPU 模板统一暴露给 guest 的特性集，开启相关缓解开关。
* **模糊测试**：用 `cargo-fuzz` 覆盖 virtqueue 与 `virtio-blk` 请求解析。

### 阶段 7：快照与恢复
* **保存内容**：vCPU 的 regs、sregs、MSRs、LAPIC、xsave、KVM clock，设备状态，以及客户机内存。增量快照需在内存槽上设置 `KVM_MEM_LOG_DIRTY_PAGES` 并读取脏页位图。
* **恢复**：用 `MAP_PRIVATE` 映射内存文件，可配合 `userfaultfd` 做懒加载。
* **克隆唯一性**：重新播种 RNG（如 vmgenid）、更新 MAC/IP 与时钟，避免多个克隆共享熵或网络身份。

---

## 四、内存开销优化

* 客户机内存用 `MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE`，靠缺页按需分配。
* 视场景选择 THP 或 hugetlbfs。
* 用 `virtio-balloon` 在运行时回收空闲页。

---

## 五、技术选型

* **语言**：Rust。
* **学习目的**：阶段 1–2 直接用 `libc::ioctl` 与 `mmap`，理解 KVM 底层。
* **快速原型**：复用 rust-vmm 的 `kvm-ioctls`、`vm-memory`、`linux-loader`、`vm-superio`、`event-manager`。
* **参考源码**：Firecracker、Cloud Hypervisor。`rust-vmm/vmm-reference` 可作阅读材料，但更新不活跃，引用前请核对其当前状态，不要作为依赖基础。
* **架构**：本文以 x86_64 为主。aarch64 需另写：GIC、FDT，无 PIT 与 i8042。

---

## 六、里程碑总览

| 阶段 | 内容 | 依赖 |
| :--- | :--- | :--- |
| 1 | 最小 KVM 循环（实模式） | — |
| 2 | irqchip、CPUID、长模式、引导内核到 panic、串口 | 1 |
| 3 | 事件循环、virtio-mmio、`virtio-blk`、挂载根文件系统 | 2 |
| 4 | MP table/ACPI、i8042、多 vCPU | 3 |
| 5 | `virtio-net`、REST API、其他 virtio 设备 | 3 |
| 6 | 限流、Jailer、seccomp、模糊测试 | 4、5 |
| 7 | 快照与恢复 | 4、6 |
