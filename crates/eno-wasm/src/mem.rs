use libwasm_engine::runtime::{MemoryAddress, Store};
use std::cell::Cell;
use std::rc::Rc;

pub const ERRNO_SUCCESS: i32 = 0;
pub const ERRNO_ACCES: i32 = 2;
pub const ERRNO_BADF: i32 = 8;
pub const ERRNO_EXIST: i32 = 20;
pub const ERRNO_FAULT: i32 = 21;
pub const ERRNO_INVAL: i32 = 28;
pub const ERRNO_IO: i32 = 29;
pub const ERRNO_ISDIR: i32 = 31;
pub const ERRNO_NOENT: i32 = 44;
pub const ERRNO_NOSYS: i32 = 52;
pub const ERRNO_NOTDIR: i32 = 54;
pub const ERRNO_NOTEMPTY: i32 = 55;
pub const ERRNO_PERM: i32 = 63;

pub fn map_io_err(e: &std::io::Error) -> i32 {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::NotFound => ERRNO_NOENT,
        ErrorKind::PermissionDenied => ERRNO_ACCES,
        ErrorKind::AlreadyExists => ERRNO_EXIST,
        ErrorKind::InvalidInput => ERRNO_INVAL,
        ErrorKind::IsADirectory => ERRNO_ISDIR,
        ErrorKind::NotADirectory => ERRNO_NOTDIR,
        ErrorKind::DirectoryNotEmpty => ERRNO_NOTEMPTY,
        _ => ERRNO_IO,
    }
}

pub fn get_mem(mem_cell: &Rc<Cell<Option<MemoryAddress>>>) -> Result<MemoryAddress, i32> {
    mem_cell.get().ok_or(ERRNO_FAULT)
}

pub fn read_bytes(store: &Store, mem: MemoryAddress, ptr: u32, len: u32) -> Result<Vec<u8>, i32> {
    let bytes = store.memory(mem).bytes();
    let start = ptr as usize;
    let end = start.checked_add(len as usize).ok_or(ERRNO_FAULT)?;
    if end > bytes.len() {
        return Err(ERRNO_FAULT);
    }
    Ok(bytes[start..end].to_vec())
}

pub fn read_str(store: &Store, mem: MemoryAddress, ptr: u32, len: u32) -> Result<String, i32> {
    let b = read_bytes(store, mem, ptr, len)?;
    String::from_utf8(b).map_err(|_| ERRNO_INVAL)
}

pub fn write_bytes(store: &mut Store, mem: MemoryAddress, ptr: u32, data: &[u8]) -> Result<(), i32> {
    let bytes = store.memory_mut(mem).bytes_mut();
    let start = ptr as usize;
    let end = start.checked_add(data.len()).ok_or(ERRNO_FAULT)?;
    if end > bytes.len() {
        return Err(ERRNO_FAULT);
    }
    bytes[start..end].copy_from_slice(data);
    Ok(())
}

pub fn read_u32(store: &Store, mem: MemoryAddress, ptr: u32) -> Result<u32, i32> {
    let b = read_bytes(store, mem, ptr, 4)?;
    Ok(u32::from_le_bytes(b.try_into().unwrap()))
}

pub fn write_u8(store: &mut Store, mem: MemoryAddress, ptr: u32, val: u8) -> Result<(), i32> {
    write_bytes(store, mem, ptr, &[val])
}

pub fn write_u16(store: &mut Store, mem: MemoryAddress, ptr: u32, val: u16) -> Result<(), i32> {
    write_bytes(store, mem, ptr, &val.to_le_bytes())
}

pub fn write_u32(store: &mut Store, mem: MemoryAddress, ptr: u32, val: u32) -> Result<(), i32> {
    write_bytes(store, mem, ptr, &val.to_le_bytes())
}

pub fn write_u64(store: &mut Store, mem: MemoryAddress, ptr: u32, val: u64) -> Result<(), i32> {
    write_bytes(store, mem, ptr, &val.to_le_bytes())
}
