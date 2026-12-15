//! 保存 Windows 时区键，日期和夏令时由系统转换。
use super::*;
use crate::clock;
use windows::Win32::System::Time::*;
use windows::core::HSTRING;

type Zone=DYNAMIC_TIME_ZONE_INFORMATION;
fn string(chars:&[u16])->String {
    String::from_utf16_lossy(&chars[..chars.iter().position(|&c|c==0).unwrap_or(chars.len())])
}

fn zones()->&'static [(String,Zone)] {
    static ZONES:std::sync::OnceLock<Vec<(String,Zone)>>=std::sync::OnceLock::new();
    ZONES.get_or_init(||{
        let mut zones=Vec::new();
        for i in 0.. {
            let mut zone=Zone::default();
            if unsafe { EnumDynamicTimeZoneInformation(i,&mut zone) }!=0 { break }
            zones.push((string(&zone.TimeZoneKeyName),zone));
        }
        zones
    })
}

fn convert(t:i64,z:&Zone)->Option<(i32,String,String)> {
    let (y,m,d)=clock::civil(t.div_euclid(86400) as i32);
    let utc=SYSTEMTIME { wYear:y as u16,wMonth:m as u16,wDay:d as u16,wHour:(t.rem_euclid(86400)/3600) as u16,
        wMinute:(t.rem_euclid(3600)/60) as u16,..Default::default() };
    let mut local=SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(z),&utc,&mut local).ok()?; }
    let day=clock::days_from_civil(local.wYear as i32,local.wMonth as u32,local.wDay as u32);
    // 用系统换算后的实际时差判断，回拨当天两次同名时刻也可区分。
    let bias=t.div_euclid(60)-i64::from(day)*1440-i64::from(local.wHour)*60-i64::from(local.wMinute);
    let daylight=z.DaylightBias!=z.StandardBias && bias==i64::from(z.Bias+z.DaylightBias) && z.DaylightName[0]!=0;
    let name=string(if daylight { &z.DaylightName } else { &z.StandardName });
    Some((day,format!("{:02}:{:02}",local.wHour,local.wMinute),name))
}

pub(super) fn display()->(String,String) {
    let t=clock::now();
    let mut local=Zone::default();
    unsafe { GetDynamicTimeZoneInformation(&mut local); }
    let (day,mut short,name)=convert(t,&local).unwrap_or_else(||(clock::local_day(t),clock::moment(t,clock::Tz::Local),string(&local.StandardName)));
    let full=|date,name:&str,time:&str|{
        let (y,m,d)=clock::civil(date);
        format!("{name}  {y:04}-{m:02}-{d:02}  {time}")
    };
    let mut hint=full(day,&name,&short);
    let key=sidebar::clock_zone();
    if !key.is_empty() && let Some((_,zone))=zones().iter().find(|(name,_)|name==&key)
        && let Some((date,time,name))=convert(t,zone) {
        short+=&format!("   ·   {time}");
        if date!=day { short+=&format!(" {:+}",date-day); }
        hint+=&format!("     /     {}",full(date,&name,&time));
    }
    (short,hint)
}

pub(super) fn arm(bar:HWND) {
    let ms=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    unsafe { SetTimer(Some(bar),1,60000-(ms%60000) as u32,None); }
}

pub(super) fn choose(bar:HWND) {
    let selected=sidebar::clock_zone();
    unsafe {
        let Ok(menu)=CreatePopupMenu() else { return };
        let items=zones();
        let add=|menu:HMENU,id:usize,key:&str,label:&str|{
            let flag=if key==selected { MF_CHECKED } else { MF_UNCHECKED };
            let _=AppendMenuW(menu,MF_STRING|flag,id,&HSTRING::from(label));
        };
        add(menu,1,"","仅本地时间");
        for (key,label) in [("China Standard Time","北京"),("Pacific Standard Time","洛杉矶"),("Eastern Standard Time","纽约"),("GMT Standard Time","伦敦"),("Tokyo Standard Time","东京"),("UTC","UTC")] {
            if let Some(i)=items.iter().position(|v|v.0==key) { add(menu,i+2,key,label); }
        }
        if let Ok(all)=CreatePopupMenu() {
            for (i,(name,z)) in items.iter().enumerate() {
                add(all,i+2,name,&format!("{}   ·   {}",string(&z.StandardName),name));
            }
            if AppendMenuW(menu,MF_POPUP,all.0 as usize,w!("全部时区")).is_err() { let _=DestroyMenu(all); }
        }
        let mut pt=POINT { x:0,y:height(bar) };
        let _=GetCursorPos(&mut pt);
        let id=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTALIGN,pt.x,pt.y,Some(0),bar,None).0;
        let _=DestroyMenu(menu);
        if id>0 {
            sidebar::set_clock_zone(items.get((id-2) as usize).map_or_else(String::new,|v|v.0.clone()));
            let _=InvalidateRect(Some(bar),None,false);
        }
    }
}

#[test]
fn windows_pacific_spring_transition_and_cross_day() {
    let z=&zones().iter().find(|v|v.0=="Pacific Standard Time").unwrap().1;
    let at=|s|convert(clock::parse_iso(s).unwrap(),z).unwrap();
    assert_eq!(at("2026-03-08T09:59:00Z").1,"01:59");
    assert_eq!(at("2026-03-08T10:00:00Z").1,"03:00");
    assert_eq!(at("2026-03-08T09:59:00Z").2,string(&z.StandardName));
    assert_eq!(at("2026-03-08T10:00:00Z").2,string(&z.DaylightName));
    assert_eq!(at("2026-11-01T08:30:00Z").2,string(&z.DaylightName));
    assert_eq!(at("2026-11-01T09:30:00Z").2,string(&z.StandardName));
    assert_eq!(at("2026-01-01T02:00:00Z").0,clock::days_from_civil(2025,12,31));
}
