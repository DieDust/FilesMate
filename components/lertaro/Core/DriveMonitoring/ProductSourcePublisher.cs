using System.Security.Cryptography;
using System.Text.Json;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.DriveMonitoring;
// Called only inside the bound ProductOutputCapability.Run ordinary writer.
// Input/legacy records are never overwritten. Immutable audit records are NOT authority.
internal sealed class ProductSourcePublisher {
 ProductSourceRecord current;string? recordPath;readonly string outputRoot;string? expectedCommitSha;bool unknown;
 internal Action<string>? FaultPoint {get;set;} // internal deterministic fault tests only
 internal string? CurrentRecordPath=>recordPath;
 internal string? CurrentGeneration=>recordPath==null?null:current.Generation;
 internal (string Path,string Generation) PublishForOwner(string snapshot,ulong journal,long cursor,string sha){var path=Publish(snapshot,journal,cursor,sha);return(path,current.Generation);}
 internal ProductSourcePublisher(ProductSourceRecord template,string? initialPath,string approvedOutputRoot,string? expectedCommitSha256){
  current=template;recordPath=initialPath;outputRoot=Path.GetFullPath(approvedOutputRoot);expectedCommitSha=expectedCommitSha256;
  if(!Path.IsPathFullyQualified(approvedOutputRoot)||expectedCommitSha256 is {} h&&(h.Length!=64||!h.All(Uri.IsHexDigit)))throw new InvalidDataException("commit_binding");
 }
 static string Hash(Stream s){s.Position=0;string hash=Convert.ToHexString(SHA256.HashData(s));s.Position=0;return hash;}
 static byte[] ReadBounded(Stream s){if(s.Length>16384)throw new InvalidDataException("source_record_large");s.Position=0;var bytes=new byte[checked((int)s.Length)];s.ReadExactly(bytes);return bytes;}
 static bool IdentityEqual(ProductSourceRecord a,ProductSourceRecord b)=>a.SourceId==b.SourceId&&a.RootId==b.RootId&&a.Serial==b.Serial&&StringComparer.OrdinalIgnoreCase.Equals(a.Root,b.Root)&&StringComparer.OrdinalIgnoreCase.Equals(a.Guid,b.Guid);
 void Scope(ProductSourceRecord r){if(!System.Guid.TryParseExact(r.Generation,"N",out var id)||r.Generation!=id.ToString("N")||!StringComparer.OrdinalIgnoreCase.Equals(r.SnapshotPath,Path.Combine(outputRoot,r.Generation+".idx")))throw new InvalidDataException("commit_snapshot_scope");}
 FileStream Verify(ProductSourceRecord r){Scope(r);var pin=ProductCommitNamespace.PinFile(r.SnapshotPath);try{if(!Hash(pin).Equals(r.Hash,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("snapshot_hash");using var h=Snapshot.Open(r.SnapshotPath);r.CheckSnapshotHeader(h);if(!h.IsComplete)throw new InvalidDataException("snapshot_incomplete");return pin;}catch{pin.Dispose();throw;}}
 internal string Publish(string snapshot,ulong journal,long cursor,string sha){
  if(unknown)throw new InvalidDataException("commit_reconciliation_required");
  ProductOutputPrivacy.Require(outputRoot);
  var generation=Path.GetFileNameWithoutExtension(snapshot);if(!System.Guid.TryParseExact(generation,"N",out _)||!Path.IsPathFullyQualified(snapshot)||sha.Length!=64||!sha.All(Uri.IsHexDigit)||cursor<0)throw new InvalidDataException("publication_fields");
  var next=current with{Generation=generation,SnapshotPath=Path.GetFullPath(snapshot),Hash=sha,Journal=journal,Cursor=cursor};
  using var parents=new ProductCommitNamespace.Parents(outputRoot);
  using var nextPin=Verify(next);
  using var gate=ProductCommitNamespace.Gate(outputRoot,true,CancellationToken.None);
  ProductSnapshotWriteScope.RequirePublishedIdentity(outputRoot,next.SnapshotPath,nextPin);
  string stable=Path.Combine(outputRoot,ProductCommitNamespace.CommitName);ProductSourceRecord? previous=null;
  if(expectedCommitSha==null){if(File.Exists(stable)||Directory.Exists(stable))throw new InvalidDataException("commit_conflict");}
  else{
   using var oldPin=ProductCommitNamespace.PinFile(stable);
   if(!Hash(oldPin).Equals(expectedCommitSha,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("commit_conflict");
   var old=ProductSourceRecord.LoadCommit(oldPin);
   if(current!=old.Item1&&current!=old.Item2)throw new InvalidDataException("commit_selected_generation_conflict");
   // Explicit previous restore must retain its actually verified generation,
   // never promote a damaged current into the verified fallback slot.
   previous=current;
   if(!IdentityEqual(old.Item1,next)||journal!=old.Item1.Journal||cursor<old.Item1.Cursor||generation==old.Item1.Generation||generation==old.Item2?.Generation)throw new InvalidDataException("commit_lineage");
  }
  // An imported outside seed is not silently copied or named as an owned previous.
  using var previousPin=previous==null?null:Verify(previous);
  using var previousAudit=previous==null?null:ProductCommitNamespace.PinFile(previous.SnapshotPath+".source.json");
  if(previousAudit!=null&&ProductSourceRecord.LoadVerifiedStream(previousAudit)!=previous)throw new InvalidDataException("commit_previous_audit_mismatch");
  // A fresh writer repairs ownership of its verified selected commit before moving
  // authority forward. Covers a prior process stopping after commit but before ledger.
  if(previous!=null)ProductGenerationOwnershipLedger.RegisterVerifiedPublication(outputRoot,previous,ReadBounded(previousAudit!),previousPin!,previousAudit!);
  var data=new{schema=1,source_id=next.SourceId,identity=new{root_path=next.Root,volume_guid=next.Guid,volume_serial=next.Serial,root_file_id=next.RootId},current=Generation(next),previous=previous==null?null:Generation(previous)};
  byte[] bytes=JsonSerializer.SerializeToUtf8Bytes(data);
  if(bytes.Length>16384)throw new InvalidDataException("source_record_large");
  string audit=next.SnapshotPath+".source.json";WriteNew(audit,bytes);
  using var auditPin=ProductCommitNamespace.PinFile(audit);if(!ReadBounded(auditPin).AsSpan().SequenceEqual(bytes))throw new InvalidDataException("publication_readback");auditPin.Position=0;if(ProductSourceRecord.LoadVerifiedStream(auditPin)!=next)throw new InvalidDataException("publication_readback");
  string pending=Path.Combine(outputRoot,"commit-"+System.Guid.NewGuid().ToString("N")+".pending");WriteNew(pending,bytes);
  bool attempted=false;
  try{
   FaultPoint?.Invoke("before_commit");attempted=true;
   if(expectedCommitSha==null)File.Move(pending,stable,false);else File.Replace(pending,stable,null,true);
   FaultPoint?.Invoke("after_commit");
   Confirm(stable,bytes,next);
  }catch{
   if(!attempted)throw;
   // Never infer commit failure from an exception after the atomic namespace step.
   // Exact readback reconciles success; anything else latches until fresh resolver.
   try{Confirm(stable,bytes,next);}catch{unknown=true;throw new InvalidDataException("commit_outcome_unknown");}
  }
  // A commit can succeed even if ownership persistence fails. Stop this writer; never
  // falsely report rollback, delete the generation, or continue creating untracked snapshots.
  try{FaultPoint?.Invoke("before_ownership_registration");ProductGenerationOwnershipLedger.RegisterVerifiedPublication(outputRoot,next,bytes,nextPin,auditPin);}
  catch{unknown=true;throw new InvalidDataException("commit_succeeded_ownership_registration_required");}
  expectedCommitSha=Convert.ToHexString(SHA256.HashData(bytes));current=next;recordPath=stable;return stable;
 }
 static void WriteNew(string path,byte[] bytes){using var f=new FileStream(path,FileMode.CreateNew,FileAccess.Write,FileShare.None);f.Write(bytes);f.Flush(true);}
 static void Confirm(string path,byte[] bytes,ProductSourceRecord next){using var pin=ProductCommitNamespace.PinFile(path);if(!ReadBounded(pin).AsSpan().SequenceEqual(bytes))throw new InvalidDataException("commit_readback");pin.Position=0;if(ProductSourceRecord.LoadVerifiedStream(pin)!=next)throw new InvalidDataException("commit_readback");}
 static object Generation(ProductSourceRecord r)=>new{generation=r.Generation,snapshot_path=r.SnapshotPath,snapshot_sha256=r.Hash,journal_id=r.Journal,applied_usn=r.Cursor};
}
