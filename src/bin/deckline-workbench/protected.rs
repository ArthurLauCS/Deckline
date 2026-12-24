//! 工作现场和工具记录的本机加密，只有当前 Windows 用户能解开。
//! 正文用 AES-256-GCM，每次启动换一把随机密钥，密钥由 DPAPI 保护后写在密文前面。
//! DPAPI 每秒只能处理十几兆，不直接加密正文；早先由它直接加密的记录照常能读。
use std::{collections::HashMap,io,sync::Mutex};
use windows::{core::w,Win32::{Foundation::{LocalFree,HLOCAL},Security::Cryptography::*}};

pub const LIMIT:usize=128*1024*1024;
const INVALID:io::ErrorKind=io::ErrorKind::InvalidData;
const MAGIC:&[u8]=b"DLAES1\0";
type Key=[u8;32];

/// 是不是现在的写法。
pub fn current(data:&[u8])->bool { data.starts_with(MAGIC) }

pub fn protect(data:&[u8],seal:bool)->io::Result<Vec<u8>> {
    if data.is_empty() || data.len()>if seal { LIMIT } else { LIMIT+65536 } { return Err(INVALID.into()) }
    if seal {
        let (wrapped,key)=own_key()?;
        let (mut nonce,mut tag)=([0;12],[0;16]);
        random(&mut nonce)?;
        let body=aes(&key,&mut nonce,&mut tag,data,true)?;
        return Ok([MAGIC,&(wrapped.len() as u32).to_le_bytes(),&wrapped,&nonce,&tag,&body].concat())
    }
    let Some(rest)=data.strip_prefix(MAGIC) else { return dpapi(data,false) };
    let part=|r:std::ops::Range<usize>|rest.get(r).ok_or(io::Error::from(INVALID));
    let end=4+u32::from_le_bytes(part(0..4)?.try_into().unwrap()) as usize;
    let mut nonce:[u8;12]=part(end..end+12)?.try_into().unwrap();
    let mut tag:[u8;16]=part(end+12..end+28)?.try_into().unwrap();
    aes(&opened(part(4..end)?)?,&mut nonce,&mut tag,&rest[end+28..],false)
}

fn random(out:&mut [u8])->io::Result<()> { unsafe { BCryptGenRandom(None,out,BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(io::Error::other) }

/// 本次启动写记录用的密钥，和它经 DPAPI 保护后的样子。
fn own_key()->io::Result<(Vec<u8>,Key)> {
    static OWN:Mutex<Option<(Vec<u8>,Key)>>=Mutex::new(None);
    let mut own=OWN.lock().unwrap_or_else(|e|e.into_inner());
    if own.is_none() {
        let mut key=[0;32];
        random(&mut key)?;
        *own=Some((dpapi(&key,true)?,key));
    }
    Ok(own.clone().unwrap())
}

/// 解开记录里带的密钥。同一把只问 DPAPI 一次。
fn opened(wrapped:&[u8])->io::Result<Key> {
    static SEEN:Mutex<Option<HashMap<Vec<u8>,Key>>>=Mutex::new(None);
    let mut seen=SEEN.lock().unwrap_or_else(|e|e.into_inner());
    let seen=seen.get_or_insert_default();
    if let Some(key)=seen.get(wrapped) { return Ok(*key) }
    let key:Key=dpapi(wrapped,false)?.try_into().map_err(|_|INVALID)?;
    seen.insert(wrapped.into(),key);
    Ok(key)
}

fn aes(key:&Key,nonce:&mut [u8;12],tag:&mut [u8;16],data:&[u8],seal:bool)->io::Result<Vec<u8>> {
    let info=BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize:size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,dwInfoVersion:BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce:nonce.as_mut_ptr(),cbNonce:12,pbTag:tag.as_mut_ptr(),cbTag:16,..Default::default()
    };
    let info=Some((&raw const info).cast());
    let (mut out,mut len,mut handle)=(vec![0;data.len()],0,BCRYPT_KEY_HANDLE::default());
    unsafe {
        BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE,&mut handle,None,key,0).ok().map_err(io::Error::other)?;
        let done=if seal { BCryptEncrypt(handle,Some(data),info,None,Some(&mut out),&mut len,BCRYPT_FLAGS(0)) }
            else { BCryptDecrypt(handle,Some(data),info,None,Some(&mut out),&mut len,BCRYPT_FLAGS(0)) };
        let _=BCryptDestroyKey(handle);
        done.ok().map_err(|_|INVALID)?;
    }
    Ok(out)
}

fn dpapi(data:&[u8],seal:bool)->io::Result<Vec<u8>> {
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
    let digit=|n|char::from_digit(n as u32,16).unwrap();
    Ok(protect(text.as_bytes(),true)?.into_iter().flat_map(|b|[digit(b>>4),digit(b&15)]).collect())
}

pub fn read(hex:&str)->Option<String> {
    if hex.len()>2*(LIMIT+65536) || hex.len()%2!=0 { return None }
    let digit=|b:u8|(b as char).to_digit(16).map(|n|n as u8);
    let bytes=hex.as_bytes().chunks_exact(2).map(|p|Some(digit(p[0])?<<4|digit(p[1])?)).collect::<Option<Vec<_>>>()?;
    String::from_utf8(protect(&bytes,false).ok()?).ok().filter(|s|s.len()<=LIMIT)
}

/// 早先由 DPAPI 直接加密的内容换成现在的写法，换不了就原样留着。
pub fn renew(hex:String)->String {
    if hex.starts_with("444c414553") { return hex }
    read(&hex).and_then(|text|seal(&text).ok()).unwrap_or(hex)
}

#[test]
fn records_are_sealed_per_message_and_reject_any_change() {
    let text="工作现场".as_bytes();
    let (a,b)=(protect(text,true).unwrap(),protect(text,true).unwrap());
    assert!(current(&a) && a!=b && !a.windows(text.len()).any(|w|w==text));
    assert_eq!(protect(&a,false).unwrap(),text);
    // 依次改动：密钥长度、受保护的密钥、随机数、校验值、正文。
    for i in [8,a.len()-text.len()-33,a.len()-text.len()-20,a.len()-text.len()-5,a.len()-1] {
        let mut bad=a.clone();
        bad[i]^=1;
        assert!(protect(&bad,false).is_err(),"{i}");
    }
    for n in [3,9,40,a.len()-text.len()-1] { assert!(protect(&a[..n],false).is_err(),"{n}"); }
    // 早先直接交给 DPAPI 的记录仍能读，读过后换成新写法。
    let old=dpapi(text,true).unwrap();
    assert!(!current(&old) && protect(&old,false).unwrap()==text);
    let hex=old.iter().map(|b|format!("{b:02x}")).collect::<String>();
    let new=renew(hex.clone());
    assert!(new!=hex && read(&new).as_deref()==Some("工作现场") && renew(new.clone())==new);
    assert_eq!(renew("zz".into()),"zz");
}

#[test]
fn round_trip_above_old_hex_ceiling() {
    let text="a".repeat(4*1024*1024+1);
    assert_eq!(read(&seal(&text).unwrap()).as_deref(),Some(text.as_str()));
    assert!(protect(b"bad",false).unwrap_err().raw_os_error().is_some());
}
