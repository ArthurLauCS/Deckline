//! 保存 Windows 时区键，日期和夏令时由系统转换。
use super::*;
use crate::clock;
use windows::Win32::System::Time::*;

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
    display_at(clock::now(),&sidebar::clock_zone())
}

fn display_at(t:i64,key:&str)->(String,String) {
    let selected=if key.is_empty() { None } else { zones().iter().find(|(name,_)|name==key) };
    let (day,short,name)=selected.and_then(|(_,zone)|convert(t,zone)).unwrap_or_else(||{
        let mut local=Zone::default();
        unsafe { GetDynamicTimeZoneInformation(&mut local); }
        convert(t,&local).unwrap_or_else(||(clock::local_day(t),clock::moment(t),string(&local.StandardName)))
    });
    let (y,m,d)=clock::civil(day);
    let hint=format!("{name}  {y:04}-{m:02}-{d:02}  {short}");
    (short,hint)
}

pub(super) fn arm(bar:HWND) {
    let ms=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    unsafe { SetTimer(Some(bar),1,60000-(ms%60000) as u32,None); }
}

/// 该时区此刻相对 UTC 的分钟数，夏令时按系统换算后的实际时刻计。
fn offset(t:i64,z:&Zone)->Option<i64> {
    let (y,m,d)=clock::civil(t.div_euclid(86400) as i32);
    let utc=SYSTEMTIME { wYear:y as u16,wMonth:m as u16,wDay:d as u16,wHour:(t.rem_euclid(86400)/3600) as u16,
        wMinute:(t.rem_euclid(3600)/60) as u16,..Default::default() };
    let mut local=SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(z),&utc,&mut local).ok()?; }
    let day=clock::days_from_civil(local.wYear as i32,local.wMonth as u32,local.wDay as u32);
    Some(i64::from(day)*1440+i64::from(local.wHour)*60+i64::from(local.wMinute)-t.div_euclid(60))
}

fn utc(minutes:i64)->String {
    let sign=if minutes<0 { '-' } else { '+' };
    format!("UTC{sign}{:02}:{:02}",minutes.abs()/60,minutes.abs()%60)
}

fn local_zone()->Zone {
    let mut local=Zone::default();
    unsafe { GetDynamicTimeZoneInformation(&mut local); }
    local
}

/// 悬停浮层的两行：完整时区名，以及日期、时刻和 UTC 偏移。
pub(super) fn tip()->[String;2] { tip_at(clock::now(),&sidebar::clock_zone()) }

fn tip_at(t:i64,key:&str)->[String;2] {
    let (short,hint)=display_at(t,key);
    let zone=zones().iter().find(|(name,_)|!key.is_empty() && name==key).map(|v|v.1).unwrap_or_else(local_zone);
    let name=hint.split("  ").next().unwrap_or_default().to_owned();
    let date=hint.split("  ").nth(1).unwrap_or_default();
    let shift=offset(t,&zone).map(utc).unwrap_or_default();
    let place=if key.is_empty() { crate::language::tr("本地时间","Local time").to_owned() } else { key.to_owned() };
    [format!("{name} · {place}"),format!("{date} {short} · {shift}")]
}

/// 常用时区的系统名和叫法。
fn common_zones()->Vec<(&'static str,&'static str)> {
    use crate::language::tr;
    vec![("China Standard Time",tr("北京","Beijing")),("Pacific Standard Time",tr("洛杉矶","Los Angeles")),("Eastern Standard Time",tr("纽约","New York")),("GMT Standard Time",tr("伦敦","London")),("Tokyo Standard Time",tr("东京","Tokyo")),("UTC","UTC")]
}

/// 设置里的常用时区：叫法、系统名和是不是正在用。用的不在常用里时，另给出它的名字。
pub(super) fn picks()->(Vec<(String,String,bool)>,Option<String>) {
    let now=sidebar::clock_zone();
    let mut list=vec![(crate::language::tr("本地时间","Local time").to_owned(),String::new(),now.is_empty())];
    list.extend(common_zones().into_iter().map(|(key,label)|(label.to_owned(),key.to_owned(),now==key)));
    let more=(!list.iter().any(|z|z.2)).then(||zones().iter().find(|z|z.0==now).map_or(now.clone(),|z|string(&z.1.StandardName)));
    (list,more)
}

/// 时区菜单的常用行与全部时区。标题含 UTC 偏移和该时区此刻的时间。
fn rows_at(t:i64,selected:&str)->(Vec<sidebar::menu::ZoneRow>,Vec<sidebar::menu::ZoneRow>) {
    use crate::language::tr;
    use sidebar::menu::ZoneRow;
    let items=zones();
    let line=|label:&str,z:&Zone|{
        let shift=offset(t,z).map(utc).unwrap_or_default();
        let time=convert(t,z).map(|v|v.1).unwrap_or_default();
        format!("{label} · {shift} · {time}")
    };
    let mut common=vec![ZoneRow { title:line(tr("本地时间","Local time"),&local_zone()),key:String::new(),checked:selected.is_empty() }];
    for (key,label) in common_zones() {
        if let Some((_,z))=items.iter().find(|v|v.0==key) { common.push(ZoneRow { title:line(label,z),key:key.into(),checked:key==selected }); }
    }
    let mut all:Vec<_>=items.iter().map(|(name,z)|(offset(t,z).unwrap_or_default(),name,z)).collect();
    all.sort_by(|a,b|a.0.cmp(&b.0).then_with(||a.1.cmp(b.1)));
    let all=all.into_iter().map(|(shift,name,z)|ZoneRow {
        title:format!("{} · {} · {}",utc(shift),string(&z.StandardName),convert(t,z).map(|v|v.1).unwrap_or_default()),
        key:name.clone(),checked:*name==selected,
    }).collect();
    (common,all)
}

/// 在鼠标的位置打开时区菜单，给设置窗口用。
pub(super) fn choose_here(hwnd:HWND) {
    let (common,all)=rows_at(clock::now(),&sidebar::clock_zone());
    let mut at=POINT::default();
    unsafe { let _=GetCursorPos(&mut at); let _=ScreenToClient(hwnd,&mut at); }
    let _=sidebar::menu::zone_menu(hwnd,common,all,at);
}

pub(super) fn choose(bar:HWND) {
    let (common,all)=rows_at(clock::now(),&sidebar::clock_zone());
    let left=unsafe {
        let mut rc=RECT::default();
        let _=GetClientRect(bar,&mut rc);
        let scale=GetDpiForWindow(bar) as f32/96.;
        rc.right-(138.*scale).round() as i32-GetWindowLongPtrW(bar,CLOCK_SPAN) as i32
    };
    let _=sidebar::menu::zone_menu(bar,common,all,POINT { x:left.max(0),y:height(bar) });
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

#[test]
fn selected_zone_is_the_only_clock_and_hint() {
    let t=clock::parse_iso("2026-01-01T02:00:00Z").unwrap();
    for (key,expected,date) in [("Pacific Standard Time","18:00","2025-12-31"),("China Standard Time","10:00","2026-01-01"),
        ("Eastern Standard Time","21:00","2025-12-31"),("GMT Standard Time","02:00","2026-01-01"),
        ("Tokyo Standard Time","11:00","2026-01-01"),("UTC","02:00","2026-01-01"),("India Standard Time","07:30","2026-01-01")] {
        let (short,hint)=display_at(t,key);
        assert_eq!(short,expected);
        let zone=&zones().iter().find(|z|z.0==key).unwrap().1;
        assert_eq!(hint,format!("{}  {date}  {expected}",string(&zone.StandardName)));
    }
    assert_eq!(display_at(t,"missing"),display_at(t,""));
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    sidebar::install(frame).unwrap();
    for key in ["","China Standard Time","Pacific Standard Time","UTC","India Standard Time"] {
        sidebar::set_clock_zone(key.into());
        let (short,hint)=display();
        assert_eq!(short.len(),5,"{key} {short}");
        assert!(hint.ends_with(&short) && !hint.contains('/'));
    }
}

#[test]
fn zone_rows_carry_offsets_and_sort_all_zones_by_offset() {
    let t=clock::parse_iso("2026-01-01T02:00:00Z").unwrap();
    let (common,all)=rows_at(t,"China Standard Time");
    assert!(!common[0].checked && common[0].key.is_empty());
    let beijing=common.iter().find(|z|z.key=="China Standard Time").unwrap();
    assert!(beijing.checked && beijing.title.contains("UTC+08:00") && beijing.title.ends_with("10:00"),"{}",beijing.title);
    let india=all.iter().find(|z|z.key=="India Standard Time").unwrap();
    assert!(india.title.starts_with("UTC+05:30") && india.title.ends_with("07:30"));
    let shifts:Vec<i64>=all.iter().map(|z|offset(t,&zones().iter().find(|v|v.0==z.key).unwrap().1).unwrap()).collect();
    assert!(shifts.windows(2).all(|w|w[0]<=w[1]));
    assert_eq!(all.iter().filter(|z|z.checked).count(),1);
    assert_eq!(utc(-210),"UTC-03:30");
    let [name,when]=tip_at(t,"Pacific Standard Time");
    assert!(name.ends_with("Pacific Standard Time"));
    assert_eq!(when,"2025-12-31 18:00 · UTC-08:00");
}
