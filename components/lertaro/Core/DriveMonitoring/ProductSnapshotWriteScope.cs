using System.Text.Json;
using System.Text.Json.Serialization;
namespace Lertaro.Core.DriveMonitoring;
// Only ordinary ProductOutputCapability.Run establishes this synchronous write scope.
// Provenance is flushed before any large snapshot byte; no retirement/deletion authority.
internal sealed class ProductSnapshotWriteScope:IDisposable {
 [ThreadStatic]static string? active;
 [ThreadStatic]static bool budget,retainedBudget;readonly bool previousBudget,previousRetainedBudget;
 [ThreadStatic]internal static Action<string>? TestFault;
 readonly string? previous;bool disposed;
 internal ProductSnapshotWriteScope(string root,bool snapshotBudget=false,bool retained=false){previous=active;previousBudget=budget;previousRetainedBudget=retainedBudget;active=ProductNamespace.LocalPath(root);budget=snapshotBudget;retainedBudget=retained;}
 public void Dispose(){if(!disposed){active=previous;budget=previousBudget;retainedBudget=previousRetainedBudget;disposed=true;}}
 internal static IDisposable? Reserve(string path,long bytes)
 {
  var root=ForPath(path);if(root==null)return null;
  var storage=ProductIndexStorage.Reserve(root,bytes);
  try
  {
   if(retainedBudget)ProductSnapshotBudget.RequireRetainedCapacity(root,bytes);
   else if(budget||File.Exists(Path.Combine(root,ProductSnapshotBudget.Name))||File.Exists(Path.Combine(root,ProductSnapshotBudget.PolicyName)))ProductSnapshotBudget.Reserve(root,bytes);
   return storage;
  }
  catch {storage?.Dispose();throw;}
 }
 internal static string? ForPath(string path){if(active==null)return null;var full=ProductNamespace.LocalPath(path);var generation=Path.GetFileNameWithoutExtension(full);if(!Guid.TryParseExact(generation,"N",out var id)||generation!=id.ToString("N")||full!=Path.Combine(active,generation+".idx"))throw new InvalidDataException("inflight_scope");return active;}
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]internal sealed record Entry(string Generation,ProductFileIdentity FileIdentity);
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]internal sealed record Ledger(int Schema,ProductFileIdentity OutputIdentity,Entry[] Entries);
 internal const string Name="inflight-ledger.json";
 static void Unique(JsonElement e){if(e.ValueKind==JsonValueKind.Object){var keys=new HashSet<string>(StringComparer.Ordinal);foreach(var p in e.EnumerateObject()){if(!keys.Add(p.Name))throw new InvalidDataException("inflight_duplicate_field");Unique(p.Value);}}else if(e.ValueKind==JsonValueKind.Array)foreach(var p in e.EnumerateArray())Unique(p);}
 internal static Ledger Load(string root){using var parent=new ProductCommitNamespace.Parents(root);ProductOutputPrivacy.RequireAcl(root);using var pin=new ProductNamespace.Pins(root,true);var id=ProductNamespace.Identity(pin.Leaf,true);using var file=ProductCommitNamespace.PinFile(Path.Combine(root,Name));if(file.Length>2*1024*1024)throw new InvalidDataException("inflight_ledger_size");var bytes=new byte[checked((int)file.Length)];file.ReadExactly(bytes);using var doc=JsonDocument.Parse(bytes,new JsonDocumentOptions{MaxDepth=16});Unique(doc.RootElement);var ledger=JsonSerializer.Deserialize<Ledger>(bytes)??throw new InvalidDataException("inflight_invalid");if(ledger.Schema!=1||ledger.OutputIdentity!=id||ledger.Entries==null)throw new InvalidDataException("inflight_identity");var seen=new HashSet<string>(StringComparer.Ordinal);foreach(var e in ledger.Entries){if(!Guid.TryParseExact(e.Generation,"N",out var g)||g.ToString("N")!=e.Generation||!seen.Add(e.Generation)||e.FileIdentity.Serial64!=id.Serial64)throw new InvalidDataException("inflight_entry");}return ledger;}
 // Writer gate and this root's ordinary output grant are held by reclamation.
 internal static int ReclaimUnreferenced(string root, HashSet<string> protect, CancellationToken cancel)
 {
     string ledgerPath = Path.Combine(root, Name);
     if (!File.Exists(ledgerPath)) return 0;
     var old = Load(root);
     var keep = new List<Entry>(old.Entries.Length);
     foreach (var entry in old.Entries)
     {
         cancel.ThrowIfCancellationRequested();
         var path = Path.Combine(root, entry.Generation + ".idx");
         if (protect.Contains(path) ||
             !ProductIndexReclamation.TryDelete(path + ".tmp", entry.FileIdentity) ||
             !ProductIndexReclamation.TryDelete(path, entry.FileIdentity)) keep.Add(entry);
     }
     if (keep.Count == old.Entries.Length) return 0;
     var pending = Path.Combine(root, "inflight-pending-" + Guid.NewGuid().ToString("N") + ".json");
     using (var file = new FileStream(pending, FileMode.CreateNew, FileAccess.Write, FileShare.None))
     {
         JsonSerializer.Serialize(file, old with { Entries = keep.ToArray() });
         file.Flush(true);
     }
     File.Replace(pending, ledgerPath, null, true);
     if (!Load(root).Entries.SequenceEqual(keep)) throw new InvalidDataException("inflight_reclaim_readback");
     return old.Entries.Length - keep.Count;
 }
 internal static void RequirePublishedIdentity(string root,string path,FileStream verified){
  if(active==null&&!File.Exists(Path.Combine(root,Name)))return; // legacy/test publisher without an output capability
  if(active!=null&&ForPath(path)!=root)throw new InvalidDataException("inflight_scope");
  var generation=Path.GetFileNameWithoutExtension(path);var entry=Load(root).Entries.SingleOrDefault(e=>e.Generation==generation);
  if(entry==null||entry.FileIdentity!=ProductNamespace.Identity(verified.SafeFileHandle,false))throw new InvalidDataException("inflight_identity_changed");
 }
 // Remove only weaker in-flight metadata whose exact file identity is durably
 // reachable through the verified active ownership ledger. Interrupted writes stay.
 internal static int CompleteRegistered(string root,CancellationToken cancel){
  if(!File.Exists(Path.Combine(root,Name)))return 0;RecoverableGenerationRetirement.RequireOrdinary();using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,false,cancel);var owned=ProductGenerationOwnershipLedger.LoadActiveUnderGate(root,cancel);var old=Load(root);var complete=owned.ToDictionary(t=>t.Record.Generation,t=>t.Index.Identity,StringComparer.Ordinal);var keep=old.Entries.Where(e=>!complete.TryGetValue(e.Generation,out var id)||id!=e.FileIdentity).ToArray();if(keep.Length==old.Entries.Length)return 0;
  var next=old with{Entries=keep};var bytes=JsonSerializer.SerializeToUtf8Bytes(next);var pending=Path.Combine(root,"inflight-pending-"+Guid.NewGuid().ToString("N")+".json");using(var f=new FileStream(pending,FileMode.CreateNew,FileAccess.Write,FileShare.None)){f.Write(bytes);f.Flush(true);}cancel.ThrowIfCancellationRequested();try{File.Replace(pending,Path.Combine(root,Name),null,true);var actual=Load(root);if(actual.OutputIdentity!=next.OutputIdentity||!actual.Entries.SequenceEqual(next.Entries))throw new InvalidDataException("inflight_complete_readback");}catch{try{var actual=Load(root);if(actual.OutputIdentity==next.OutputIdentity&&actual.Entries.SequenceEqual(next.Entries))return old.Entries.Length-keep.Length;}catch{}ProductRetirementSafety.RetainUnknown(root,old);throw new InvalidDataException("inflight_complete_outcome_unknown");}return old.Entries.Length-keep.Length;
 }
 internal static ProductFileIdentity Record(string root,string path,FileStream empty){
  RecoverableGenerationRetirement.RequireOrdinary();ProductOutputPrivacy.Require(root);using var parents=new ProductCommitNamespace.Parents(root);using var pin=new ProductNamespace.Pins(root,true);using var gate=ProductCommitNamespace.Gate(root,true,CancellationToken.None);var id=ProductNamespace.Identity(pin.Leaf,true);if(empty.Length!=0||path!=Path.Combine(root,Path.GetFileName(path)))throw new InvalidDataException("inflight_initial_file");var generation=Path.GetFileNameWithoutExtension(path);if(!Guid.TryParseExact(generation,"N",out var g)||g.ToString("N")!=generation||path!=Path.Combine(root,generation+".idx"))throw new InvalidDataException("inflight_generation");var identity=ProductNamespace.Identity(empty.SafeFileHandle,false);
  var retired=Path.Combine(root,"retirement-"+generation+".json");if(File.Exists(retired)||Directory.Exists(retired))throw new InvalidDataException("inflight_retired_generation");
  var pointer=Path.Combine(root,Name);var old=File.Exists(pointer)?Load(root):new Ledger(1,id,Array.Empty<Entry>());if(old.Entries.Any(e=>e.Generation==generation))throw new InvalidDataException("inflight_generation_exists");var next=old with{Entries=old.Entries.Append(new Entry(generation,identity)).ToArray()};var bytes=JsonSerializer.SerializeToUtf8Bytes(next);if(bytes.Length>2*1024*1024)throw new InvalidDataException("inflight_ledger_size");var pending=Path.Combine(root,"inflight-pending-"+Guid.NewGuid().ToString("N")+".json");using(var f=new FileStream(pending,FileMode.CreateNew,FileAccess.Write,FileShare.None)){f.Write(bytes);f.Flush(true);}if(File.Exists(pointer))File.Replace(pending,pointer,null,true);else File.Move(pending,pointer,false);var loaded=Load(root);if(loaded.Entries.Length!=next.Entries.Length||loaded.Entries[^1]!=next.Entries[^1])throw new InvalidDataException("inflight_readback");TestFault?.Invoke("after_record");return identity;
 }
}
