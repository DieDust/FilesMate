//! Remembers user intent only. Neither a volume ID nor this preference is a grant.
use serde::{Deserialize,Serialize};
#[derive(Clone,Debug,Default,Serialize,Deserialize)]
#[serde(transparent)]
pub struct LiveResumeIntents(Vec<(u8,String)>);
impl LiveResumeIntents {
    pub fn contains(&self,letter:u8,identity:&str)->bool{
        letter.is_ascii_uppercase()&&valid(identity)&&self.0.iter().any(|(k,v)|*k==letter&&v==identity)
    }
    pub fn set(&mut self,letter:u8,identity:&str,remember:bool){
        if !letter.is_ascii_uppercase()||!valid(identity){return}
        // A recycled letter never transfers a prior choice. Replacing it takes a new explicit choice.
        if !remember{self.0.retain(|(k,v)|*k!=letter||v!=identity);return}
        self.0.retain(|(k,_)|*k!=letter);self.0.push((letter,identity.to_string()));self.0.sort_by_key(|x|x.0);
    }
}
fn valid(s:&str)->bool{s.len()==64&&s.as_bytes().iter().all(|c|c.is_ascii_digit()||matches!(c,b'a'..=b'f'))}
pub(super) fn read_intents<'de,D:serde::Deserializer<'de>>(d:D)->Result<LiveResumeIntents,D::Error>{
    // Bad optional intent must not discard the rest of an otherwise valid user profile.
    let v=serde_json::Value::deserialize(d)?;let Some(rows)=v.as_array() else{return Ok(Default::default())};
    if rows.len()>26{return Ok(Default::default())}
    let mut out=LiveResumeIntents::default();
    for row in rows{
        let Some(r)=row.as_array().filter(|x|x.len()==2)else{return Ok(Default::default())};
        let Some(k)=r[0].as_u64().and_then(|n|u8::try_from(n).ok()).filter(|n|n.is_ascii_uppercase())else{return Ok(Default::default())};
        let Some(s)=r[1].as_str().filter(|v|valid(v))else{return Ok(Default::default())};
        if out.0.iter().any(|(old,_)|*old==k){return Ok(Default::default())}out.set(k,s,true)
    }Ok(out)
}
#[cfg(test)]mod tests{use super::*;
#[derive(Default,Serialize,Deserialize)]#[serde(default)]struct Disk{#[serde(default,deserialize_with="read_intents")]intents:LiveResumeIntents}
#[test]fn old_profile_has_no_resume_intent(){let d:Disk=serde_json::from_str("{}").unwrap();assert!(d.intents.0.is_empty());}
#[test]fn two_restarts_replacement_and_removal(){
 let a="1".repeat(64);let b="2".repeat(64);let c="3".repeat(64);let mut d=Disk::default();d.intents.set(b'C',&a,true);d.intents.set(b'D',&b,true);
 let mut r:Disk=serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();assert!(r.intents.contains(b'C',&a)&&r.intents.contains(b'D',&b));assert!(!r.intents.contains(b'C',&c));r.intents.set(b'C',&c,false);assert!(r.intents.contains(b'C',&a));
 r.intents.set(b'C',&a,false);let r:Disk=serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();assert!(!r.intents.contains(b'C',&a)&&r.intents.contains(b'D',&b));
}
#[test]fn ambiguous_or_malformed_sets_never_invite_resume(){
 for raw in [serde_json::json!([[67,"bad"]]),serde_json::json!([[67,"a".repeat(64)],[67,"b".repeat(64)]]),serde_json::json!(null),serde_json::json!({"admin":true})]{let d:Disk=serde_json::from_value(serde_json::json!({"intents":raw})).unwrap();assert!(d.intents.0.is_empty())}
}
}
