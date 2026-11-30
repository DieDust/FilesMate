using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
namespace Lertaro.Core.DriveMonitoring;
// Immutable ownership evidence + one explicitly named atomic pointer. No discovery scan.
// Records only previously verified committed generations; not an authorization to delete.
internal static class ProductGenerationOwnershipLedger {
 const string Pointer="ownership-ledger.json";
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]internal sealed record Entry(string Generation,string ReceiptSha256,string? ReceiptName=null);
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]internal sealed record Index(int Schema,ProductFileIdentity OutputIdentity,string SourceId,Entry[] Entries,ArchiveLink? ArchiveHead=null);
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]internal sealed record ArchiveLink(string Name,string Sha256);
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]sealed record ArchiveSegment(int Schema,ProductFileIdentity OutputIdentity,string SourceId,ArchiveLink? Previous,Entry Entry,string IntentName,string IntentSha256);
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]internal sealed record Receipt(int Schema,ProductFileIdentity OutputIdentity,string Generation,string AuthorityBytesBase64,string AuthoritySha256,RecoverableGenerationRetirement.Leaf Index,RecoverableGenerationRetirement.Leaf Audit);
 static string ReceiptPath(string root,string generation){if(!Guid.TryParseExact(generation,"N",out var g)||g.ToString("N")!=generation)throw new InvalidDataException("ledger_generation");return Path.Combine(root,"ownership-"+generation+".json");}
 static string EntryPath(string root,Entry entry){if(entry.ReceiptName==null)return ReceiptPath(root,entry.Generation);var prefix="ownership-"+entry.Generation+"-";var name=entry.ReceiptName;if(!name.StartsWith(prefix,StringComparison.Ordinal)||!name.EndsWith(".json",StringComparison.Ordinal)||!Guid.TryParseExact(name.Substring(prefix.Length,name.Length-prefix.Length-5),"N",out var nonce)||name!=prefix+nonce.ToString("N")+".json")throw new InvalidDataException("ledger_receipt_name");return Path.Combine(root,name);}

 static string Sha(byte[] bytes)=>Convert.ToHexString(SHA256.HashData(bytes));
 static byte[] Read(string path,int max){using var f=ProductCommitNamespace.PinFile(path);if(f.Length>max)throw new InvalidDataException("ledger_document_size");var bytes=new byte[checked((int)f.Length)];f.ReadExactly(bytes);return bytes;}
 static void Unique(JsonElement node){if(node.ValueKind==JsonValueKind.Object){var seen=new HashSet<string>(StringComparer.Ordinal);foreach(var p in node.EnumerateObject()){if(!seen.Add(p.Name))throw new InvalidDataException("ledger_duplicate");Unique(p.Value);}}else if(node.ValueKind==JsonValueKind.Array)foreach(var item in node.EnumerateArray())Unique(item);}
 static T Parse<T>(byte[] bytes) where T:class {using var doc=JsonDocument.Parse(bytes,new JsonDocumentOptions{MaxDepth=16});Unique(doc.RootElement);return JsonSerializer.Deserialize<T>(bytes)??throw new InvalidDataException("ledger_invalid");}
 static void Write(string path,byte[] bytes){using var f=new FileStream(path,FileMode.CreateNew,FileAccess.Write,FileShare.None);f.Write(bytes);f.Flush(true);}
 static bool SourceEqual(ProductSourceRecord a,ProductSourceRecord b)=>a.SourceId==b.SourceId&&a.RootId==b.RootId&&a.Serial==b.Serial&&a.Journal==b.Journal&&StringComparer.OrdinalIgnoreCase.Equals(a.Root,b.Root)&&StringComparer.OrdinalIgnoreCase.Equals(a.Guid,b.Guid);
 static (ProductFileIdentity Id,ProductSourceRecord Source,byte[] Authority) Current(string root){using var rootPin=new ProductNamespace.Pins(root,true);var id=ProductNamespace.Identity(rootPin.Leaf,true);var bytes=Read(Path.Combine(root,ProductCommitNamespace.CommitName),16384);using var stream=new MemoryStream(bytes,false);var current=ProductSourceRecord.LoadCommit(stream).Current;return(id,current,bytes);}
 static string ArchivePath(string root,ArchiveLink link){const string prefix="ownership-archive-";var name=link.Name;if(name==null||!name.StartsWith(prefix,StringComparison.Ordinal)||!name.EndsWith(".json",StringComparison.Ordinal)||name.Length!=prefix.Length+32+5||!Guid.TryParseExact(name.Substring(prefix.Length,32),"N",out var id)||name!=prefix+id.ToString("N")+".json"||link.Sha256==null||link.Sha256.Length!=64||!link.Sha256.All(Uri.IsHexDigit))throw new InvalidDataException("ledger_archive_link");return Path.Combine(root,name);}
 static void ValidateEntry(string root,Entry entry){if(entry==null)throw new InvalidDataException("ledger_entries");ReceiptPath(root,entry.Generation);EntryPath(root,entry);if(entry.ReceiptSha256==null||entry.ReceiptSha256.Length!=64||!entry.ReceiptSha256.All(Uri.IsHexDigit))throw new InvalidDataException("ledger_entries");}
 static Index ReadIndex(string root,ProductFileIdentity id,string source)=>ReadIndex(root,id,source,out _);
 static Index ReadIndex(string root,ProductFileIdentity id,string source,out byte[] bytes){bytes=Read(Path.Combine(root,Pointer),2*1024*1024);var pointer=Parse<Index>(bytes);if(pointer.Schema<1||pointer.Schema>3||pointer.OutputIdentity!=id||pointer.SourceId!=source||pointer.Entries==null||(pointer.Schema<3&&pointer.ArchiveHead!=null))throw new InvalidDataException("ledger_identity");if(pointer.ArchiveHead!=null)ArchivePath(root,pointer.ArchiveHead);var keys=new HashSet<string>(StringComparer.Ordinal);foreach(var e in pointer.Entries){ValidateEntry(root,e);if(!keys.Add(e.Generation))throw new InvalidDataException("ledger_entries");}return pointer;}

 // caller supplies the current Ticket from full shared resolver verification. Rechecks exact
 // authority under the same writer gate before any persistence; no gap is silently accepted.
 internal static void Register(RecoverableGenerationRetirement.Ticket ticket,CancellationToken cancel){
  RecoverableGenerationRetirement.RequireOrdinary();var root=ticket.Output;ProductRetirementSafety.RequireKnown(root);ProductOutputPrivacy.Require(root);using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,false,cancel);ProductRetirementSafety.RequireKnown(root);var now=Current(root);if(now.Id!=ticket.OutputIdentity||now.Source!=ticket.Record||!Sha(now.Authority).Equals(ticket.ObservedCommitSha,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("ledger_commit_changed");
  // Re-read both exact held leaves; never trust an earlier ticket if bytes/identity changed.
  VerifyLeaf(ticket.Index);VerifyLeaf(ticket.Audit);
  Persist(root,ticket,now.Id,now.Source.SourceId,now.Authority);
 }
 // Publisher calls only while holding writer gate and the verified immutable leaf pins.
 // Reuses already hashed pinned snapshot rather than reading the entire volume snapshot twice.
 internal static void RegisterVerifiedPublication(string root,ProductSourceRecord record,byte[] authority,FileStream index,FileStream audit){
  RecoverableGenerationRetirement.RequireOrdinary();ProductRetirementSafety.RequireKnown(root);ProductOutputPrivacy.Require(root);using var pin=new ProductNamespace.Pins(root,true);var id=ProductNamespace.Identity(pin.Leaf,true);
  var ticket=new RecoverableGenerationRetirement.Ticket(root,Sha(authority),id,record,new(record.SnapshotPath,index.Length,ProductNamespace.Identity(index.SafeFileHandle,false),record.Hash.ToUpperInvariant()),new(record.SnapshotPath+".source.json",audit.Length,ProductNamespace.Identity(audit.SafeFileHandle,false),Sha(authority)));
  Persist(root,ticket,id,record.SourceId,authority);
 }
 static void Persist(string root,RecoverableGenerationRetirement.Ticket ticket,ProductFileIdentity outputId,string sourceId,byte[] authority){
  var receipt=new Receipt(1,outputId,ticket.Record.Generation,Convert.ToBase64String(authority),ticket.ObservedCommitSha,ticket.Index,ticket.Audit);var bytes=JsonSerializer.SerializeToUtf8Bytes(receipt);var digest=Sha(bytes);
  var path=Path.Combine(root,Pointer);var old=File.Exists(path)?ReadIndex(root,outputId,sourceId):new Index(2,outputId,sourceId,Array.Empty<Entry>());var existing=old.Entries.SingleOrDefault(e=>e.Generation==receipt.Generation);
  if(existing!=null){if(!existing.ReceiptSha256.Equals(digest,StringComparison.OrdinalIgnoreCase)||!Read(EntryPath(root,existing),65536).AsSpan().SequenceEqual(bytes))throw new InvalidDataException("ledger_receipt_conflict");return;}
  // Unique immutable receipt: a crash during this write leaves an unreferenced orphan,
  // never a fixed-name obstacle to repairing a previously committed generation.
  var entry=new Entry(receipt.Generation,digest,"ownership-"+receipt.Generation+"-"+Guid.NewGuid().ToString("N")+".json");Write(EntryPath(root,entry),bytes);
  var next=old with{Schema=Math.Max(2,old.Schema),Entries=old.Entries.Append(entry).ToArray()};var nextBytes=JsonSerializer.SerializeToUtf8Bytes(next);if(nextBytes.Length>2*1024*1024)throw new InvalidDataException("ledger_document_size");var pending=Path.Combine(root,"ownership-pending-"+Guid.NewGuid().ToString("N")+".json");Write(pending,nextBytes);
  try{if(File.Exists(path))File.Replace(pending,path,null,true);else File.Move(pending,path,false);if(!Read(path,2*1024*1024).AsSpan().SequenceEqual(nextBytes))throw new InvalidDataException("ledger_readback");}catch{try{if(Read(path,2*1024*1024).AsSpan().SequenceEqual(nextBytes))return;}catch{}ProductRetirementSafety.RetainUnknown(root,ticket);throw new InvalidDataException("ledger_outcome_unknown");}
 }

 static void VerifyLeaf(RecoverableGenerationRetirement.Leaf leaf){using var f=ProductCommitNamespace.PinFile(leaf.OriginalPath);if(f.Length!=leaf.Bytes||ProductNamespace.Identity(f.SafeFileHandle,false)!=leaf.Identity||!Convert.ToHexString(SHA256.HashData(f)).Equals(leaf.Sha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("ledger_leaf_changed");}
 // Returns historical provenance, NOT current eligibility. Executor must still recheck current,
 // previous, actual positions/identity/hash, reader DELETE conflicts and same writer gate.
 internal static IReadOnlyList<RecoverableGenerationRetirement.Ticket> Load(string ownedOutput,CancellationToken cancel){
  var root=ProductNamespace.LocalPath(ownedOutput);using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,false,cancel);return LoadActiveUnderGate(root,cancel);
 }
 // Caller must already own the shared writer gate; never opens a second gate.
 internal static IReadOnlyList<RecoverableGenerationRetirement.Ticket> LoadActiveUnderGate(string ownedOutput,CancellationToken cancel){
  RecoverableGenerationRetirement.RequireOrdinary();var root=ProductNamespace.LocalPath(ownedOutput);ProductOutputPrivacy.Require(root);ProductRetirementSafety.RequireKnown(root);using var parents=new ProductCommitNamespace.Parents(root);var now=Current(root);var pointer=ReadIndex(root,now.Id,now.Source.SourceId);var result=new List<RecoverableGenerationRetirement.Ticket>();
  foreach(var entry in pointer.Entries){cancel.ThrowIfCancellationRequested();result.Add(ReadTicket(root,now.Id,now.Source,entry));}
  return result;
 }
 static RecoverableGenerationRetirement.Ticket ReadTicket(string root,ProductFileIdentity outputId,ProductSourceRecord current,Entry entry){
  ValidateEntry(root,entry);
  var bytes=Read(EntryPath(root,entry),65536);if(!Sha(bytes).Equals(entry.ReceiptSha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("ledger_receipt_hash");var r=Parse<Receipt>(bytes);if(r.Schema!=1||r.OutputIdentity!=outputId||r.Generation!=entry.Generation||r.AuthorityBytesBase64.Length>24000)throw new InvalidDataException("ledger_receipt_identity");var authority=Convert.FromBase64String(r.AuthorityBytesBase64);if(authority.Length>16384||!Sha(authority).Equals(r.AuthoritySha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("ledger_authority_hash");using var stream=new MemoryStream(authority,false);var source=ProductSourceRecord.LoadCommit(stream).Current;if(source.Generation!=r.Generation||!SourceEqual(source,current)||!StringComparer.OrdinalIgnoreCase.Equals(source.SnapshotPath,Path.Combine(root,r.Generation+".idx"))||r.Index.OriginalPath!=source.SnapshotPath||r.Audit.OriginalPath!=source.SnapshotPath+".source.json"||!r.Index.Sha256.Equals(source.Hash,StringComparison.OrdinalIgnoreCase)||r.Index.Bytes<0||r.Audit.Bytes<0)throw new InvalidDataException("ledger_provenance");return new(root,r.AuthoritySha256,outputId,source,r.Index,r.Audit);
 }
 static bool SameTicket(RecoverableGenerationRetirement.Ticket a,RecoverableGenerationRetirement.Ticket b)=>a.Output==b.Output&&a.OutputIdentity==b.OutputIdentity&&a.Record==b.Record&&a.Index==b.Index&&a.Audit==b.Audit&&a.ObservedCommitSha.Equals(b.ObservedCommitSha,StringComparison.OrdinalIgnoreCase);
 // Caller already holds the shared writer gate. A false result means inactive only;
 // it never infers ownership from an archive orphan, filename, or absent active entry.
 internal static bool VerifyActiveTicketUnderGate(RecoverableGenerationRetirement.Ticket ticket){
  RecoverableGenerationRetirement.RequireOrdinary();var root=ProductNamespace.LocalPath(ticket.Output);ProductOutputPrivacy.Require(root);ProductRetirementSafety.RequireKnown(root);using var parents=new ProductCommitNamespace.Parents(root);var now=Current(root);
  if(now.Id!=ticket.OutputIdentity||!SourceEqual(now.Source,ticket.Record))throw new InvalidDataException("ledger_ticket_identity");var pointer=ReadIndex(root,now.Id,now.Source.SourceId);var entry=pointer.Entries.SingleOrDefault(e=>e.Generation==ticket.Record.Generation);if(entry==null)return false;
  if(!SameTicket(ticket,ReadTicket(root,now.Id,now.Source,entry)))throw new InvalidDataException("ledger_ticket_changed");return true;
 }
 static void VerifyArchiveHead(string root,ProductFileIdentity outputId,string sourceId,ArchiveLink head){
  var bytes=Read(ArchivePath(root,head),65536);if(!Sha(bytes).Equals(head.Sha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("ledger_archive_hash");var segment=Parse<ArchiveSegment>(bytes);
  if(segment.Schema!=1||segment.OutputIdentity!=outputId||segment.SourceId!=sourceId)throw new InvalidDataException("ledger_archive_identity");ValidateEntry(root,segment.Entry);if(segment.Previous!=null)ArchivePath(root,segment.Previous);
  if(segment.IntentName!="retirement-"+segment.Entry.Generation+".json"||segment.IntentSha256==null||segment.IntentSha256.Length!=64||!segment.IntentSha256.All(Uri.IsHexDigit))throw new InvalidDataException("ledger_archive_intent_hash");
 }
 // Moves only the active pointer entry, never any snapshot or receipt. Archive state is
 // a historical observation, not deletion permission or a substitute for fresh eligibility.
 internal static bool ArchiveQuarantined(RecoverableGenerationRetirement.Ticket ticket,CancellationToken cancel,Action<string>? fault=null){
  RecoverableGenerationRetirement.RequireOrdinary();var root=ProductNamespace.LocalPath(ticket.Output);ProductOutputPrivacy.Require(root);ProductRetirementSafety.RequireKnown(root);using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,false,cancel);ProductRetirementSafety.RequireKnown(root);
  var now=Current(root);if(now.Id!=ticket.OutputIdentity||!SourceEqual(now.Source,ticket.Record))throw new InvalidDataException("ledger_archive_identity");using var authorityStream=new MemoryStream(now.Authority,false);var pair=ProductSourceRecord.LoadCommit(authorityStream);if(pair.Current.Generation==ticket.Record.Generation||pair.Previous?.Generation==ticket.Record.Generation)throw new InvalidDataException("ledger_archive_protected");
  var old=ReadIndex(root,now.Id,now.Source.SourceId,out var oldBytes);var entry=old.Entries.SingleOrDefault(e=>e.Generation==ticket.Record.Generation);if(entry==null)return false; // Already inactive: no assertion about orphan files or historic state.
  if(old.ArchiveHead!=null)VerifyArchiveHead(root,now.Id,now.Source.SourceId,old.ArchiveHead);
  if(!SameTicket(ticket,ReadTicket(root,now.Id,now.Source,entry)))throw new InvalidDataException("ledger_archive_ticket_changed");
  if(RecoverableGenerationRetirement.InspectIntentUnderGate(ticket)!="quarantined")throw new InvalidDataException("ledger_archive_not_quarantined");
  var intentName="retirement-"+entry.Generation+".json";var intentBytes=Read(Path.Combine(root,intentName),8192);
  var segment=new ArchiveSegment(1,now.Id,now.Source.SourceId,old.ArchiveHead,entry,intentName,Sha(intentBytes));var segmentBytes=JsonSerializer.SerializeToUtf8Bytes(segment);if(segmentBytes.Length>65536)throw new InvalidDataException("ledger_archive_size");
  var head=new ArchiveLink("ownership-archive-"+Guid.NewGuid().ToString("N")+".json",Sha(segmentBytes));var segmentPath=ArchivePath(root,head);Write(segmentPath,segmentBytes);if(!Read(segmentPath,65536).AsSpan().SequenceEqual(segmentBytes))throw new InvalidDataException("ledger_archive_readback");fault?.Invoke("after_archive_segment");cancel.ThrowIfCancellationRequested();
  var latest=Current(root);if(latest.Id!=now.Id||!latest.Authority.AsSpan().SequenceEqual(now.Authority)||!Read(Path.Combine(root,Pointer),2*1024*1024).AsSpan().SequenceEqual(oldBytes))throw new InvalidDataException("ledger_archive_revision_changed");
  if(RecoverableGenerationRetirement.InspectIntentUnderGate(ticket)!="quarantined"||!Read(Path.Combine(root,intentName),8192).AsSpan().SequenceEqual(intentBytes))throw new InvalidDataException("ledger_archive_intent_changed");
  var next=old with{Schema=3,Entries=old.Entries.Where(e=>e.Generation!=entry.Generation).ToArray(),ArchiveHead=head};var bytes=JsonSerializer.SerializeToUtf8Bytes(next);if(bytes.Length>2*1024*1024)throw new InvalidDataException("ledger_document_size");var pending=Path.Combine(root,"ownership-pending-"+Guid.NewGuid().ToString("N")+".json");Write(pending,bytes);fault?.Invoke("before_archive_pointer");cancel.ThrowIfCancellationRequested();
  // Recheck after the explicit fault seam as well; production writers share this gate.
  if(!Read(Path.Combine(root,Pointer),2*1024*1024).AsSpan().SequenceEqual(oldBytes)||!Current(root).Authority.AsSpan().SequenceEqual(now.Authority))throw new InvalidDataException("ledger_archive_revision_changed");
  try{File.Replace(pending,Path.Combine(root,Pointer),null,true);fault?.Invoke("after_archive_pointer");if(!Read(Path.Combine(root,Pointer),2*1024*1024).AsSpan().SequenceEqual(bytes))throw new InvalidDataException("ledger_archive_readback");}
  catch{try{if(Read(Path.Combine(root,Pointer),2*1024*1024).AsSpan().SequenceEqual(bytes))return true;}catch{}ProductRetirementSafety.RetainUnknown(root,ticket);throw new InvalidDataException("ledger_archive_outcome_unknown");}
  return true;
 }
 // Explicit bounded history verification. Production scheduling uses Load (active only),
 // never this full-chain walk. Exceeding the caller's cap fails rather than silently truncating.
 internal static IReadOnlyList<RecoverableGenerationRetirement.Ticket> LoadArchived(string ownedOutput,CancellationToken cancel,int maxSegments=64){
  if(maxSegments<1||maxSegments>4096)throw new ArgumentOutOfRangeException(nameof(maxSegments));RecoverableGenerationRetirement.RequireOrdinary();var root=ProductNamespace.LocalPath(ownedOutput);ProductOutputPrivacy.Require(root);ProductRetirementSafety.RequireKnown(root);using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,false,cancel);return LoadArchivedUnderGate(root,cancel,maxSegments);
 }
 internal static IReadOnlyList<RecoverableGenerationRetirement.Ticket> LoadArchivedUnderGate(string root,CancellationToken cancel,int maxSegments){
  if(maxSegments<1||maxSegments>4096)throw new InvalidDataException("preview_limit");RecoverableGenerationRetirement.RequireOrdinary();ProductRetirementSafety.RequireKnown(root);var now=Current(root);var pointer=ReadIndex(root,now.Id,now.Source.SourceId);var head=pointer.ArchiveHead;var names=new HashSet<string>(StringComparer.Ordinal);var generations=new HashSet<string>(pointer.Entries.Select(e=>e.Generation),StringComparer.Ordinal);var result=new List<RecoverableGenerationRetirement.Ticket>();
  while(head!=null){cancel.ThrowIfCancellationRequested();if(result.Count>=maxSegments)throw new InvalidDataException("ledger_archive_page_limit");var path=ArchivePath(root,head);if(!names.Add(head.Name))throw new InvalidDataException("ledger_archive_cycle");var bytes=Read(path,65536);if(!Sha(bytes).Equals(head.Sha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("ledger_archive_hash");var segment=Parse<ArchiveSegment>(bytes);if(segment.Schema!=1||segment.OutputIdentity!=now.Id||segment.SourceId!=now.Source.SourceId)throw new InvalidDataException("ledger_archive_identity");ValidateEntry(root,segment.Entry);if(!generations.Add(segment.Entry.Generation))throw new InvalidDataException("ledger_archive_duplicate");if(segment.IntentName!="retirement-"+segment.Entry.Generation+".json"||!Sha(Read(Path.Combine(root,segment.IntentName),8192)).Equals(segment.IntentSha256,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("ledger_archive_intent_hash");result.Add(ReadTicket(root,now.Id,now.Source,segment.Entry));head=segment.Previous;}
  return result;
 }

}
