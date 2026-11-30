use super::*;
#[test]
fn metadata_win32_hresult_retains_real_os_codes() {
    for code in [5_u32, 32, 2, 995] {
        let original = windows::core::Error::from_hresult(windows::core::HRESULT((0x8007_0000 | code) as i32));
        let converted = metadata_windows_error(original);
        assert_eq!(converted.raw_os_error(), Some(code as i32));
    }
}
#[test]
fn metadata_non_win32_hresult_retains_original_native_error() {
    let hresult = windows::core::HRESULT(0x8000_4005_u32 as i32);
    let original = windows::core::Error::from_hresult(hresult);
    let message = original.to_string();
    let converted = metadata_windows_error(original);
    assert_eq!(converted.raw_os_error(), None);
    assert_eq!(converted.to_string(), message);
    assert_eq!(converted.get_ref().unwrap().downcast_ref::<windows::core::Error>().unwrap().code(), hresult);
}
