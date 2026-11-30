"""Emit a bound Rust regression over exact desktop methods and real Catalog.

Run this with an output directory, then compile emitted boundary.rs with the
existing workspace dependencies (BOUNDARY.json records all source slices).
No product/window/OS discovery is started by this generator.
"""
from pathlib import Path
import hashlib,json,sys
HERE=Path(__file__).resolve().parent;W=HERE.parents[2]
source=W/'crates/desktop/src/workspace_policy/cloud.rs'
application=W/'crates/application/src/cloud_locations.rs'
out=Path(sys.argv[1]).resolve();out.mkdir(parents=True,exist_ok=False)
sha=lambda b:hashlib.sha256(b).hexdigest()
b=source.read_bytes();s=b.decode('utf8');a=application.read_bytes();text=a.decode('utf8')
# Exact complete method region, excluding only the separate rendering methods.
start=s.index('#[derive(Default)]');end=s.index('    fn cloud_add_button(')
methods=s[start:end]+'}\n'
catalog=text[:text.index('#[cfg(test)]')]
adapter=(HERE/'cloud_mode/adapter.rs').read_bytes();cases=(HERE/'cloud_mode/cases.rs').read_bytes()
result=b'#![allow(dead_code,unused_imports)]\n'+adapter+b'\nmod catalog {\n'+catalog.encode('utf8')+(HERE/'cloud_mode/backend.rs').read_bytes()+b'\n}\nuse catalog::{Catalog,Owner,Published};\nmod cloud_message {pub(super) fn display(s:&str)->String{s.into()}}\n'+methods.encode('utf8')+b'\n'+cases
(out/'boundary.rs').write_bytes(result)
plan=dict(source=str(source),source_sha256=sha(b),application=str(application),application_sha256=sha(a),desktop_slice_sha256=sha(s[start:end].encode('utf8')),catalog_slice_sha256=sha(catalog.encode('utf8')),generated_sha256=sha(result),adapter_sha256=sha(adapter),cases_sha256=sha(cases),limitations=['GPUI Context/Entity/Task/prompt adapters are inert; not full Browser or GUI','Native Backend replaced by finite in-memory spy; actual Catalog scheduling/thread/cancellation/publishing unchanged','UI-only cloud_message projection inert; not localization tests'],bound_files=[dict(path=str(p),bytes=p.stat().st_size,sha256=sha(p.read_bytes())) for p in (source,application,Path(__file__),HERE/'cloud_mode/adapter.rs',HERE/'cloud_mode/cases.rs',HERE/'cloud_mode/backend.rs')])
(out/'BOUNDARY.json').write_bytes((json.dumps(plan,indent=2)+'\n').encode('utf8'))
print(json.dumps(dict(emitted=str(out/'boundary.rs'),generated_sha256=sha(result),actual_desktop_methods=True,actual_catalog=True,native_io=False)))
