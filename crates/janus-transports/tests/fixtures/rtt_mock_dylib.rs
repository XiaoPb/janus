//! Own synthetic exports only; no SEGGER symbols, code, or hardware access.
#[repr(C)]
struct Start {
    address: u32,
    reserved: [u32; 3],
}
#[repr(C)]
struct Descriptor {
    index: i32,
    direction: u32,
    name: [u8; 32],
    capacity: u32,
    flags: u32,
}
#[repr(C)]
struct Status {
    transferred: u32,
    read: u32,
    overflow: i32,
    running: i32,
    up: i32,
    down: i32,
    reserved: [u32; 2],
}
#[unsafe(no_mangle)]
pub unsafe extern "system" fn janus_mock_sizes(out: *mut u32, n: usize) -> i32 {
    if out.is_null() || n != 3 {
        return -1;
    }
    let values = [
        size_of::<Start>() as u32,
        size_of::<Descriptor>() as u32,
        size_of::<Status>() as u32,
    ];
    unsafe {
        std::ptr::copy_nonoverlapping(values.as_ptr(), out, 3);
    }
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "system" fn janus_mock_descriptor(
    index: i32,
    direction: u32,
    out: *mut u8,
    len: usize,
) -> i32 {
    if index != 1 || direction != 1 || out.is_null() || len != size_of::<Descriptor>() {
        return -11;
    }
    let mut name = [0u8; 32];
    name[..4].copy_from_slice(b"mock");
    let d = Descriptor {
        index,
        direction,
        name,
        capacity: 2048,
        flags: 0x40,
    };
    unsafe {
        std::ptr::copy_nonoverlapping((&raw const d).cast::<u8>(), out, len);
    }
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "system" fn janus_mock_read(out: *mut u8, n: u32) -> i32 {
    if out.is_null() || n < 3 {
        return -12;
    }
    unsafe {
        std::ptr::copy_nonoverlapping([0u8, 255, 0x55].as_ptr(), out, 3);
    }
    3
}
#[unsafe(no_mangle)]
pub unsafe extern "system" fn janus_mock_write(data: *const u8, n: u32) -> i32 {
    if data.is_null() || n != 3 {
        return -13;
    }
    if unsafe { std::slice::from_raw_parts(data, n as usize) } == [0, 255, 0x55] {
        2
    } else {
        -14
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn janus_mock_invalid_count(n: u32) -> i32 {
    n.checked_add(1)
        .and_then(|x| i32::try_from(x).ok())
        .unwrap_or(-15)
}
