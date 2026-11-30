using System.ComponentModel;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
namespace Lertaro.Core.DriveMonitoring;
internal static partial class RecoverableGenerationRetirement {
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]sealed record IntentPointer(int Schema,string Generation,string SourceId,string QuarantineName,string IntentSha256);
 static string IntentPointerPath(Ticket t)=>Path.Combine(t.Output,"retirement-"+t.Record.Generation+".json");
 static byte[] ReadIntentBytes(string path,int max){using var f=ProductCommitNamespace.PinFile(path);if(f.Length>max)throw new InvalidDataException("retire_intent_size");var bytes=new byte[checked((int)f.Length)];f.ReadExactly(bytes);return bytes;}
 static void ExactKeys(JsonElement node,params string[] keys){if(node.ValueKind!=JsonValueKind.Object||node.EnumerateObject().Any(p=>!keys.Contains(p.Name)))throw new InvalidDataException("retire_intent_fields");}
 static void RejectDuplicateFields(JsonElement x){if(x.ValueKind==JsonValueKind.Object){var keys=new HashSet<string>(StringComparer.Ordinal);foreach(var p in x.EnumerateObject()){if(!keys.Add(p.Name))throw new InvalidDataException("retire_intent_duplicate");RejectDuplicateFields(p.Value);}}else if(x.ValueKind==JsonValueKind.Array)foreach(var p in x.EnumerateArray())RejectDuplicateFields(p);}
 // Called inside existing writer gate, after flushed intent, BEFORE the first rename.
 static void PersistIntentPointer(Ticket ticket,string q,string receipt,bool flat=false){var bytes=ReadIntentBytes(receipt,65536);WriteNew(IntentPointerPath(ticket),new IntentPointer(flat?2:1,ticket.Record.Generation,ticket.Record.SourceId,flat?".":Path.GetFileName(q),Convert.ToHexString(SHA256.HashData(bytes))));}
 sealed record IntentLocation(string Q,string Receipt,string IndexTo,string AuditTo,bool Flat);
 static IntentLocation LoadIntent(Ticket ticket){
  var bytes=ReadIntentBytes(IntentPointerPath(ticket),8192);using var d=JsonDocument.Parse(bytes);RejectDuplicateFields(d.RootElement);var p=JsonSerializer.Deserialize<IntentPointer>(bytes)??throw new InvalidDataException("retire_intent_invalid");bool flat=p.Schema==2;
  if(p.Generation!=ticket.Record.Generation||p.SourceId!=ticket.Record.SourceId||(!flat&&p.Schema!=1))throw new InvalidDataException("retire_intent_scope");
  if(flat){if(p.QuarantineName!=".")throw new InvalidDataException("retire_intent_scope");}
  else if(!p.QuarantineName.StartsWith("quarantine-",StringComparison.Ordinal)||!Guid.TryParseExact(p.QuarantineName[11..],"N",out var id)||p.QuarantineName!="quarantine-"+id.ToString("N"))throw new InvalidDataException("retire_intent_scope");
  var q=flat?ticket.Output:Path.Combine(ticket.Output,p.QuarantineName);using var parents=new ProductCommitNamespace.Parents(q);using var qp=new ProductNamespace.Pins(q,true);var receipt=Path.Combine(q,flat?"retirement-"+ticket.Record.Generation+".intent.json":"intent.json");var indexTo=Path.Combine(q,(flat?"retired-":"")+Path.GetFileName(ticket.Index.OriginalPath));var auditTo=Path.Combine(q,(flat?"retired-":"")+Path.GetFileName(ticket.Audit.OriginalPath));
  var raw=ReadIntentBytes(receipt,65536);if(!Convert.ToHexString(SHA256.HashData(raw)).Equals(p.IntentSha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("retire_intent_hash");using var doc=JsonDocument.Parse(raw);RejectDuplicateFields(doc.RootElement);var x=doc.RootElement;ExactKeys(x,"schema","state","source_id","generation","observed_commit","current_commit","output_identity","quarantine_identity","index","audit","index_destination","audit_destination");
  if(x.GetProperty("schema").GetInt32()!=(flat?2:1)||x.GetProperty("source_id").GetString()!=ticket.Record.SourceId||x.GetProperty("generation").GetString()!=ticket.Record.Generation||x.GetProperty("output_identity").GetString()!=ticket.OutputIdentity.ToString()||x.GetProperty("quarantine_identity").GetString()!=ProductNamespace.Identity(qp.Leaf,true).ToString()||x.GetProperty("index").Deserialize<Leaf>()!=ticket.Index||x.GetProperty("audit").Deserialize<Leaf>()!=ticket.Audit||x.GetProperty("index_destination").GetString()!=indexTo||x.GetProperty("audit_destination").GetString()!=auditTo)throw new InvalidDataException("retire_intent_identity");return new(q,receipt,indexTo,auditTo,flat);
 }

 // A scheduler never repeats Move against an existing durable intent. Incomplete or
 // conflicting locations remain a recovery debt; no automatic overwrite or deletion.
 internal static string InspectIntent(Ticket ticket,CancellationToken cancel){
  ProductOutputPrivacy.Require(ticket.Output);using var parents=new ProductCommitNamespace.Parents(ticket.Output);using var gate=ProductCommitNamespace.Gate(ticket.Output,false,cancel);return InspectIntentUnderGate(ticket);
 }
 internal static string InspectIntentUnderGate(Ticket ticket){ProductRetirementSafety.RequireKnown(ticket.Output);
  if(!File.Exists(IntentPointerPath(ticket))){if(Directory.Exists(IntentPointerPath(ticket)))throw new InvalidDataException("retire_intent_collision");var orphan=Path.Combine(ticket.Output,"retirement-"+ticket.Record.Generation+".intent.json");if(File.Exists(orphan)||Directory.Exists(orphan))return "orphan_intent";return "absent";}
  var intent=LoadIntent(ticket);using var quarantine=new ProductCommitNamespace.Parents(intent.Q);var it=intent.IndexTo;var at=intent.AuditTo;
  return Inspect(ticket.Index,ticket.Index.OriginalPath)==Location.Missing&&Inspect(ticket.Audit,ticket.Audit.OriginalPath)==Location.Missing&&Inspect(ticket.Index,it)==Location.Matching&&Inspect(ticket.Audit,at)==Location.Matching?"quarantined":"recovery_required";
 }
 enum Location{Missing,Matching,Collision}
 static Location Inspect(Leaf leaf,string path){try{using var f=ProductCommitNamespace.PinFile(path);if(ProductNamespace.Identity(f.SafeFileHandle,false)!=leaf.Identity||f.Length!=leaf.Bytes)return Location.Collision;return Location.Matching;}catch(IOException e)when(e.InnerException is Win32Exception w&&(w.NativeErrorCode==2||w.NativeErrorCode==3)){return Location.Missing;}}
 // A verified archived ticket retains its metadata after the retired payload
 // is released. Either delete can be retried after an interruption.
 internal static bool ReclaimArchivedUnderGate(Ticket ticket)
 {
  var intent=LoadIntent(ticket);
  using var parents=new ProductCommitNamespace.Parents(intent.Q);
  ProductOutputPrivacy.RequireAcl(intent.Q);
  if(Inspect(ticket.Index,ticket.Index.OriginalPath)!=Location.Missing ||
     Inspect(ticket.Audit,ticket.Audit.OriginalPath)!=Location.Missing ||
     Inspect(ticket.Index,intent.IndexTo)==Location.Collision ||
     Inspect(ticket.Audit,intent.AuditTo)==Location.Collision)
      return false;
  return ProductIndexReclamation.TryDelete(intent.IndexTo,ticket.Index.Identity) &&
      ProductIndexReclamation.TryDelete(intent.AuditTo,ticket.Audit.Identity);
 }
 internal static bool WasReclaimedUnderGate(Ticket ticket)
 {
  var intent=LoadIntent(ticket);
  using var parents=new ProductCommitNamespace.Parents(intent.Q);
  return Inspect(ticket.Index,ticket.Index.OriginalPath)==Location.Missing &&
      Inspect(ticket.Audit,ticket.Audit.OriginalPath)==Location.Missing &&
      Inspect(ticket.Index,intent.IndexTo)==Location.Missing &&
      Inspect(ticket.Audit,intent.AuditTo)!=Location.Collision;
 }
 // Replays only a ledger-owned ticket's explicit flushed intent. Never enumerate a directory.
 // Always restores to original names; collisions preserve both sides and require manual action.
 internal static Result RecoverToOriginal(Ticket ticket,string expectedCurrentCommitSha,CancellationToken cancel,Action<string>? fault=null){
  Ordinary();ProductRetirementSafety.RequireKnown(ticket.Output);ProductOutputPrivacy.Require(ticket.Output);using var parents=new ProductCommitNamespace.Parents(ticket.Output);using var root=new ProductNamespace.Pins(ticket.Output,true);if(ProductNamespace.Identity(root.Leaf,true)!=ticket.OutputIdentity)throw new InvalidDataException("retire_output_identity_changed");
  FileStream? acquiredIndex=null,acquiredAudit=null;AuthorityPins? acquiredAuthority=null;ProductCommitNamespace.Parents? acquiredQuarantine=null;IntentLocation intent;string it,at,fromI,fromA;
  try{
   using var selectionGate=ProductCommitNamespace.Gate(ticket.Output,false,cancel);ProductRetirementSafety.RequireKnown(ticket.Output);var selected=ReadAuthorityMetadata(ticket.Output);Eligible(ticket,expectedCurrentCommitSha,selected);intent=LoadIntent(ticket);acquiredQuarantine=new ProductCommitNamespace.Parents(intent.Q);
   it=intent.IndexTo;at=intent.AuditTo;var io=Inspect(ticket.Index,ticket.Index.OriginalPath);var iq=Inspect(ticket.Index,it);var ao=Inspect(ticket.Audit,ticket.Audit.OriginalPath);var aq=Inspect(ticket.Audit,at);
   if(io==Location.Collision||iq==Location.Collision||ao==Location.Collision||aq==Location.Collision||(io==Location.Matching)==(iq==Location.Matching)||(ao==Location.Matching)==(aq==Location.Matching)){acquiredQuarantine.Dispose();return new("recovery_conflict",intent.Receipt,io==Location.Matching?ticket.Index.OriginalPath:iq==Location.Matching?it:"unknown",ao==Location.Matching?ticket.Audit.OriginalPath:aq==Location.Matching?at:"unknown",true);}
   fromI=io==Location.Matching?ticket.Index.OriginalPath:it;fromA=ao==Location.Matching?ticket.Audit.OriginalPath:at;acquiredAuthority=new AuthorityPins(ticket.Output,selected.Current,selected.Previous);acquiredIndex=ExclusiveMove(ticket.Index with{OriginalPath=fromI},false);acquiredAudit=ExclusiveMove(ticket.Audit with{OriginalPath=fromA},false);
  }catch{acquiredAudit?.Dispose();acquiredIndex?.Dispose();acquiredAuthority?.Dispose();acquiredQuarantine?.Dispose();throw;}
  using var qp=acquiredQuarantine;using var index=acquiredIndex;using var audit=acquiredAudit;using var authorityPins=acquiredAuthority;
  fault?.Invoke("before_recovery_hash");authorityPins.Verify(cancel);if(!HashOutsideGate(index,cancel).Equals(ticket.Index.Sha256,StringComparison.OrdinalIgnoreCase)||!HashOutsideGate(audit,cancel).Equals(ticket.Audit.Sha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("retire_leaf_changed");fault?.Invoke("after_recovery_hash");cancel.ThrowIfCancellationRequested();
  using var gate=ProductCommitNamespace.Gate(ticket.Output,false,cancel);ProductRetirementSafety.RequireKnown(ticket.Output);Eligible(ticket,expectedCurrentCommitSha,ReadAuthorityMetadata(ticket.Output));var latestIntent=LoadIntent(ticket);if(latestIntent!=intent)throw new InvalidDataException("retire_intent_changed");var state="recovered";
  try{if(fromI!=ticket.Index.OriginalPath){Rename(index,ticket.Index.OriginalPath);VerifyDestination(index,ticket.Index.OriginalPath);}if(fromA!=ticket.Audit.OriginalPath){Rename(audit,ticket.Audit.OriginalPath);VerifyDestination(audit,ticket.Audit.OriginalPath);}}
  catch{state="partial_recovery_required";}
  var ia=BoundedActual(index,ticket.Output);var aa=BoundedActual(audit,ticket.Output);if(ia!=ticket.Index.OriginalPath||aa!=ticket.Audit.OriginalPath||!NoSameIdentityAt(it,ticket.Index.Identity)||!NoSameIdentityAt(at,ticket.Audit.Identity)||ProductNamespace.Identity(index.SafeFileHandle,false)!=ticket.Index.Identity||ProductNamespace.Identity(audit.SafeFileHandle,false)!=ticket.Audit.Identity||index.Length!=ticket.Index.Bytes||audit.Length!=ticket.Audit.Bytes)state="partial_recovery_required";
  var result=new Result(state,intent.Receipt,ia,aa);WriteNew(Path.Combine(intent.Q,(intent.Flat?"retirement-"+ticket.Record.Generation+"-":"")+"recovery-"+Guid.NewGuid().ToString("N")+".json"),result);return result;
 }
}
