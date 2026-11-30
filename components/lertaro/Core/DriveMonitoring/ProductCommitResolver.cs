using System.Security.Cryptography;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.DriveMonitoring;
// Data selection only; this does not authorize scanning or elevated access.
internal sealed class ProductCommittedReader:IDisposable,ICommittedOwnerLifetime {
 internal ProductSourceRecord Record{get;}internal bool FellBack{get;}readonly LiveIndex live;readonly object lifetime=new();bool transferred,ownerClosed,unknown;
 internal string? AuthoritySha256{get;}internal string AuthorityPath{get;}internal string SelectedRecordPath{get;}
 internal string OwnedOutputRoot=>Path.GetDirectoryName(AuthorityPath)!;
 readonly IDisposable parents;readonly FileStream snapshotPin;readonly FileStream? recordPin;bool disposed;
 internal ProductCommittedReader(ProductSourceRecord record,bool fallback,LiveIndex live,IDisposable ancestry,FileStream pin,FileStream? audit,string authorityPath,string? authoritySha,string selectedRecordPath){Record=record;FellBack=fallback;this.live=live;parents=ancestry;snapshotPin=pin;recordPin=audit;AuthorityPath=authorityPath;AuthoritySha256=authoritySha;SelectedRecordPath=selectedRecordPath;}
 // The receiving Host or indexer becomes the sole LiveIndex owner. This lease then
 // retains only immutable file pins until that owner has actually disposed the index.
 internal LiveIndex TakeLive(){lock(lifetime){ObjectDisposedException.ThrowIf(disposed,this);if(transferred)throw new InvalidOperationException("live_already_transferred");transferred=true;return live;}}
 internal Action? BeforeOwnedDispose; // Internal failure injection; no request/CLI exposes it.
 public void ConfirmOwnerClosed(){lock(lifetime){if(unknown)throw new InvalidOperationException("reader_close_unknown");if(transferred)ownerClosed=true;}}
 public void RetainUnknown(){lock(lifetime){if(unknown)return;unknown=true;ProductRetirementSafety.RetainUnknown(OwnedOutputRoot,this);}}
 internal OwnedScope TakeOwnedScope()=>new(this,TakeLive());
 internal sealed class OwnedScope:IDisposable{readonly ProductCommittedReader lease;internal readonly LiveIndex Live;bool done;internal OwnedScope(ProductCommittedReader lease,LiveIndex live){this.lease=lease;Live=live;}public void Dispose(){if(done)return;try{lease.BeforeOwnedDispose?.Invoke();Live.Dispose();lease.ConfirmOwnerClosed();done=true;}catch{lease.RetainUnknown();throw;}}}
 public void Dispose(){lock(lifetime){if(disposed||unknown)return;if(transferred&&!ownerClosed){RetainUnknown();throw new InvalidOperationException("reader_close_unconfirmed");}try{if(!transferred){BeforeOwnedDispose?.Invoke();live.Dispose();}snapshotPin.Dispose();recordPin?.Dispose();parents.Dispose();disposed=true;}catch{RetainUnknown();throw;}}}
}
internal static partial class ProductCommitResolver {
 internal static ProductCommittedReader Open(string authorityPath,bool ownedCommit,bool allowVerifiedPrevious,CancellationToken cancel)=>OpenCore(authorityPath,ownedCommit,allowVerifiedPrevious,cancel,true);
 internal static ProductCommittedReader OpenFixture(string authorityPath,bool ownedCommit,bool allowVerifiedPrevious,CancellationToken cancel)=>OpenCore(authorityPath,ownedCommit,allowVerifiedPrevious,cancel,false);
 static ProductCommittedReader OpenCore(string path,bool commit,bool allowPrevious,CancellationToken cancel,bool fresh){
  path=Path.GetFullPath(path);string root=Path.GetDirectoryName(path)!;
  if(commit&&!StringComparer.OrdinalIgnoreCase.Equals(Path.GetFileName(path),ProductCommitNamespace.CommitName))throw new InvalidDataException("commit_path");
  using var authorityParents=new ProductCommitNamespace.Parents(root);
  // The 2-second bound is acquisition only; current implementation keeps this writer gate through full SHA/header verification. No cold-start latency/fairness claim.
  using var gate=commit?ProductCommitNamespace.Gate(root,false,cancel):null;
  using var authority=ProductCommitNamespace.PinFile(path);cancel.ThrowIfCancellationRequested();
  string? authoritySha=commit?Convert.ToHexString(SHA256.HashData(authority)):null;authority.Position=0;
  var pair=commit?ProductSourceRecord.LoadCommit(authority):(ProductSourceRecord.LoadVerifiedStream(authority),(ProductSourceRecord?)null);
  // An invalid source identity must never be repaired by choosing another generation.
  if(fresh)pair.Item1.CheckFresh();
  try{return Select(pair.Item1,false,root,commit,cancel,fresh,path,authoritySha);}
  catch(Exception e)when(allowPrevious&&commit&&pair.Item2!=null&&CanUseVerifiedPrevious(e)){
   return Select(pair.Item2,true,root,true,cancel,fresh,path,authoritySha);
  }
 }
 internal static bool CanUseVerifiedPrevious(Exception e)=>e is IOException||e is UnauthorizedAccessException||(e is InvalidDataException&&e.Message is "snapshot_hash" or "snapshot_header_mismatch" or "snapshot_incomplete" or "commit_audit_mismatch");
 static ProductCommittedReader Select(ProductSourceRecord record,bool fallback,string root,bool bounded,CancellationToken cancel,bool fresh,string authorityPath,string? authoritySha){
  if(bounded&&!StringComparer.OrdinalIgnoreCase.Equals(record.SnapshotPath,Path.Combine(root,record.Generation+".idx")))throw new InvalidDataException("commit_snapshot_scope");
  ProductCommitNamespace.Parents? parents=null;FileStream? pin=null,audit=null;Snapshot? snapshot=null;
  try{parents=new ProductCommitNamespace.Parents(Path.GetDirectoryName(record.SnapshotPath)!);pin=ProductCommitNamespace.PinFile(record.SnapshotPath);
   using var hash=IncrementalHash.CreateHash(HashAlgorithmName.SHA256);var buffer=new byte[1024*1024];int read;while((read=pin.Read(buffer,0,buffer.Length))!=0){cancel.ThrowIfCancellationRequested();hash.AppendData(buffer,0,read);}cancel.ThrowIfCancellationRequested();
   if(!Convert.ToHexString(hash.GetHashAndReset()).Equals(record.Hash,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("snapshot_hash");
   string selectedRecord=bounded?record.SnapshotPath+".source.json":authorityPath;
   if(bounded){audit=ProductCommitNamespace.PinFile(selectedRecord);if(ProductSourceRecord.LoadVerifiedStream(audit)!=record)throw new InvalidDataException("commit_audit_mismatch");}
   snapshot=Snapshot.Open(record.SnapshotPath);record.CheckSnapshotHeader(snapshot);if(!snapshot.IsComplete)throw new InvalidDataException("snapshot_incomplete");if(fresh)record.CheckFresh();
   var live=new LiveIndex(snapshot);snapshot=null;var result=new ProductCommittedReader(record,fallback,live,parents,pin,audit,authorityPath,authoritySha,selectedRecord);parents=null;pin=null;audit=null;return result;
  }finally{snapshot?.Dispose();pin?.Dispose();audit?.Dispose();parents?.Dispose();}
 }
}
