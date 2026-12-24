/// 表格列宽按内容比例分配：每列至少 min，多列时单列不超过六成，超出部分匀给其他列。
pub(super) fn spans(width:f32,weights:&[usize])->Vec<f32> {
    let n=weights.len();
    if n==0 { return Vec::new() }
    if n==1 { return vec![width] }
    let min=(width/n as f32).min(72.);
    let max=(width*0.6).max(min);
    let mut spans=vec![min;n];
    let mut capped=vec![false;n];
    let mut free=width-min*n as f32;
    while free>0.01 {
        let total:usize=weights.iter().zip(&capped).filter(|(_,c)|!**c).map(|(w,_)|(*w).max(1)).sum();
        if total==0 { break }
        let mut spill=0.;
        for i in 0..n {
            if capped[i] { continue }
            let next=spans[i]+free*weights[i].max(1) as f32/total as f32;
            if next>max { spill+=next-max; spans[i]=max; capped[i]=true; } else { spans[i]=next; }
        }
        free=spill;
        if capped.iter().all(|c|*c) { break }
    }
    spans
}

#[test]
fn table_columns_follow_content_with_minimum_and_maximum_widths() {
    let s=spans(600.,&[4,48,4]);
    assert!((s.iter().sum::<f32>()-600.).abs()<0.5);
    assert!(s[1]>s[0]*2.5 && s[1]<=360.5 && s[0]>=72. && (s[0]-s[2]).abs()<0.5);
    let s=spans(300.,&[200,4,4,4]);
    assert!(s.iter().all(|w|*w>=72.-0.01) && (s.iter().sum::<f32>()-300.).abs()<0.5);
    let even=spans(400.,&[10,10]);
    assert!((even[0]-even[1]).abs()<0.5);
}
