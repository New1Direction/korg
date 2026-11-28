#[no_mangle]
#[inline(never)]
pub extern "C" fn korg_one_use_available(consumed: u64) -> u64 {
    u64::from(consumed == 0)
}
