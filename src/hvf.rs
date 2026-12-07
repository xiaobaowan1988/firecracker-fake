//! Minimal safe-ish wrapper over Apple's Hypervisor.framework (arm64).
#![allow(non_camel_case_types)]

use std::ffi::c_void;

type hv_return_t = i32;
type hv_vcpu_t = u64;

pub const HV_MEMORY_READ: u64 = 1 << 0;
pub const HV_MEMORY_WRITE: u64 = 1 << 1;
pub const HV_MEMORY_EXEC: u64 = 1 << 2;

pub const HV_REG_PC: u32 = 31;
pub const HV_REG_CPSR: u32 = 34;

pub const EXIT_CANCELED: u32 = 0;
pub const EXIT_EXCEPTION: u32 = 1;
pub const EXIT_VTIMER: u32 = 2;

#[repr(C)]
pub struct ExitException {
    pub syndrome: u64,
    pub virtual_address: u64,
    pub physical_address: u64,
}

#[repr(C)]
pub struct VcpuExit {
    pub reason: u32,
    pub exception: ExitException,
}

#[link(name = "Hypervisor", kind = "framework")]
extern "C" {
    fn hv_vm_create(config: *mut c_void) -> hv_return_t;
    fn hv_vm_destroy() -> hv_return_t;
    fn hv_vm_map(uaddr: *mut c_void, gpa: u64, size: usize, flags: u64) -> hv_return_t;
    fn hv_vcpu_create(
        vcpu: *mut hv_vcpu_t,
        exit: *mut *const VcpuExit,
        config: *mut c_void,
    ) -> hv_return_t;
    fn hv_vcpu_destroy(vcpu: hv_vcpu_t) -> hv_return_t;
    fn hv_vcpu_run(vcpu: hv_vcpu_t) -> hv_return_t;
    fn hv_vcpu_get_reg(vcpu: hv_vcpu_t, reg: u32, value: *mut u64) -> hv_return_t;
    fn hv_vcpu_set_reg(vcpu: hv_vcpu_t, reg: u32, value: u64) -> hv_return_t;
}

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
        -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
}
const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const MAP_PRIVATE: i32 = 0x0002;
const MAP_ANON: i32 = 0x1000;

fn check(ret: hv_return_t, what: &str) -> Result<(), String> {
    if ret == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed: hv_return_t = {:#010x}", ret as u32))
    }
}

pub struct Vm;

impl Vm {
    pub fn new() -> Result<Vm, String> {
        check(unsafe { hv_vm_create(std::ptr::null_mut()) }, "hv_vm_create")?;
        Ok(Vm)
    }

    /// Allocate host memory and map it into the guest at `gpa`.
    /// `size` and `gpa` must be multiples of the 16 KiB host page size.
    pub fn map_ram(&self, gpa: u64, size: usize) -> Result<GuestMemory, String> {
        const PAGE: usize = 16 * 1024;
        if gpa as usize % PAGE != 0 || size % PAGE != 0 {
            return Err("gpa/size must be 16KiB aligned".into());
        }
        let p = unsafe {
            mmap(std::ptr::null_mut(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0)
        };
        if p as isize == -1 {
            return Err("mmap failed".into());
        }
        check(
            unsafe { hv_vm_map(p, gpa, size, HV_MEMORY_READ | HV_MEMORY_WRITE | HV_MEMORY_EXEC) },
            "hv_vm_map",
        )?;
        Ok(GuestMemory { ptr: p as *mut u8, size })
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        unsafe { hv_vm_destroy() };
    }
}

pub struct GuestMemory {
    ptr: *mut u8,
    size: usize,
}

impl GuestMemory {
    pub fn write(&mut self, offset: usize, data: &[u8]) -> Result<(), String> {
        if offset.checked_add(data.len()).map_or(true, |e| e > self.size) {
            return Err("guest memory write out of range".into());
        }
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.add(offset), data.len()) };
        Ok(())
    }
}

impl Drop for GuestMemory {
    fn drop(&mut self) {
        unsafe { munmap(self.ptr as *mut c_void, self.size) };
    }
}

/// A vCPU. Must be created and run on the same thread.
pub struct Vcpu {
    id: hv_vcpu_t,
    exit: *const VcpuExit,
}

impl Vcpu {
    pub fn new() -> Result<Vcpu, String> {
        let mut id: hv_vcpu_t = 0;
        let mut exit: *const VcpuExit = std::ptr::null();
        check(
            unsafe { hv_vcpu_create(&mut id, &mut exit, std::ptr::null_mut()) },
            "hv_vcpu_create",
        )?;
        Ok(Vcpu { id, exit })
    }

    pub fn set_reg(&self, reg: u32, v: u64) -> Result<(), String> {
        check(unsafe { hv_vcpu_set_reg(self.id, reg, v) }, "hv_vcpu_set_reg")
    }

    pub fn get_reg(&self, reg: u32) -> Result<u64, String> {
        let mut v = 0u64;
        check(unsafe { hv_vcpu_get_reg(self.id, reg, &mut v) }, "hv_vcpu_get_reg")?;
        Ok(v)
    }

    /// Run until the next VM exit and return a copy of the exit info.
    pub fn run(&self) -> Result<VcpuExit, String> {
        check(unsafe { hv_vcpu_run(self.id) }, "hv_vcpu_run")?;
        let e = unsafe { &*self.exit };
        Ok(VcpuExit {
            reason: e.reason,
            exception: ExitException {
                syndrome: e.exception.syndrome,
                virtual_address: e.exception.virtual_address,
                physical_address: e.exception.physical_address,
            },
        })
    }
}

impl Drop for Vcpu {
    fn drop(&mut self) {
        unsafe { hv_vcpu_destroy(self.id) };
    }
}
