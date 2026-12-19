//! 工作现场和项目工具记录共用当前 Windows 用户的 DPAPI 保护。
use std::io;
use windows::{core::w,Win32::{Foundation::{LocalFree,HLOCAL},Security::Cryptography::{CryptProtectData,CryptUnprotectData,CRYPT_INTEGER_BLOB,CRYPTPROTECT_UI_FORBIDDEN}}};

pub const LIMIT:usize=128*1024*1024;
const INVALID:io::ErrorKind=io::ErrorKind::InvalidData;

pub fn protect(data:&[u8],seal:bool)->io::Result<Vec<u8>> {
    if data.is_empty() || data.len()>if seal { LIMIT } else { LIMIT+65536 } { return Err(INVALID.into()) }
    let blob=CRYPT_INTEGER_BLOB { cbData:data.len() as u32,pbData:data.as_ptr().cast_mut() };
    let mut out=CRYPT_INTEGER_BLOB::default();
    unsafe {
        if seal { CryptProtectData(&blob,w!("Deckline Workbench"),None,None,None,CRYPTPROTECT_UI_FORBIDDEN,&mut out) }
        else { CryptUnprotectData(&blob,None,None,None,None,CRYPTPROTECT_UI_FORBIDDEN,&mut out) }
            .map_err(|e|{
                let code=e.code().0;
                io::Error::from_raw_os_error(if code as u32>>16==0x8007 { code&0xffff } else { code })
            })?;
        if out.pbData.is_null() { return Err(INVALID.into()) }
        let bytes=std::slice::from_raw_parts(out.pbData,out.cbData as usize).to_vec();
        let _=LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(bytes)
    }
}

pub fn seal(text:&str)->io::Result<String> {
    use std::fmt::Write;
    let data=protect(text.as_bytes(),true)?;
    let mut out=String::with_capacity(data.len()*2);
    for byte in data { write!(out,"{byte:02x}").unwrap(); }
    Ok(out)
}

pub fn read(hex:&str)->Option<String> {
    if hex.len()>2*(LIMIT+65536) || !hex.is_ascii() || hex.len()%2!=0 { return None }
    let bytes=(0..hex.len()).step_by(2).map(|i|u8::from_str_radix(&hex[i..i+2],16)).collect::<Result<Vec<_>,_>>().ok()?;
    String::from_utf8(protect(&bytes,false).ok()?).ok().filter(|s|s.len()<=LIMIT)
}

#[test]
fn round_trip_above_old_hex_ceiling() {
    let text="a".repeat(4*1024*1024+1);
    assert_eq!(read(&seal(&text).unwrap()).as_deref(),Some(text.as_str()));
    assert!(protect(b"bad",false).unwrap_err().raw_os_error().is_some());
}
