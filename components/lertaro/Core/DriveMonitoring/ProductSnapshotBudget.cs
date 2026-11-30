using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;
namespace Lertaro.Core.DriveMonitoring;
// Cumulative snapshot-write budget, NOT total directory/allocated-space accounting.
// Metadata is excluded. Reservations never decrease, including failed writes and retirement.
internal static class ProductSnapshotBudget {
 internal const string PolicyName="snapshot-write-policy.json";
 internal const string Name="snapshot-write-budget.json";
 [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]internal sealed record State(int Schema,ProductFileIdentity OutputIdentity,string SourceId,long LimitBytes,long FreeReserveBytes,long ReservedBytes,long Reservations);
 [ThreadStatic]internal static Func<string,long>? TestAvailable;
 [ThreadStatic]internal static Action<string>? TestFault;
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern bool GetDiskFreeSpaceExW(string path,out ulong available,out ulong total,out ulong free);
 internal static void Validate(long? limit,long? reserve){if(limit.HasValue!=reserve.HasValue||limit is <=0||reserve is <0)throw new InvalidDataException("snapshot_budget_configuration");}
 static long Available(string root){if(TestAvailable is {} test)return test(root);if(!GetDiskFreeSpaceExW(root,out var value,out _,out _))throw new IOException("snapshot_budget_space_unknown",new Win32Exception(Marshal.GetLastWin32Error()));return value>long.MaxValue?long.MaxValue:(long)value;}
 internal static State LoadUnderGate(string root){using var pin=new ProductNamespace.Pins(root,true);using var f=ProductCommitNamespace.PinFile(Path.Combine(root,Name));if(f.Length>4096)throw new InvalidDataException("snapshot_budget_unknown");var bytes=new byte[(int)f.Length];f.ReadExactly(bytes);using var doc=JsonDocument.Parse(bytes);var names=new HashSet<string>(StringComparer.Ordinal);foreach(var field in doc.RootElement.EnumerateObject())if(!names.Add(field.Name))throw new InvalidDataException("snapshot_budget_unknown");var s=JsonSerializer.Deserialize<State>(bytes)??throw new InvalidDataException("snapshot_budget_unknown");if(s.Schema!=1||!Guid.TryParseExact(s.SourceId,"N",out _)||s.OutputIdentity!=ProductNamespace.Identity(pin.Leaf,true)||s.LimitBytes<=0||s.FreeReserveBytes<0||s.ReservedBytes<0||s.ReservedBytes>s.LimitBytes||s.Reservations<0||(s.Reservations==0&&s.ReservedBytes!=0))throw new InvalidDataException("snapshot_budget_unknown");if(s.Reservations>0){using var witness=ProductCommitNamespace.PinFile(Path.Combine(root,"snapshot-budget-reservation-"+s.Reservations.ToString(System.Globalization.CultureInfo.InvariantCulture)+".json"));if(witness.Length>4096||JsonSerializer.Deserialize<State>(witness)!=s)throw new InvalidDataException("snapshot_budget_witness_mismatch");}return s;}
 // New empty output only. Existing valid state may be reopened with identical explicit policy.
 internal static bool Bind(string root,long? limit,long? reserve,string? sourceId=null){Validate(limit,reserve);bool present=File.Exists(Path.Combine(root,Name))||Directory.Exists(Path.Combine(root,Name))||File.Exists(Path.Combine(root,PolicyName))||Directory.Exists(Path.Combine(root,PolicyName));if(!limit.HasValue&&!present)return false;
  RecoverableGenerationRetirement.RequireOrdinary();ProductOutputPrivacy.Require(root);using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,true,CancellationToken.None);
  if(present){var old=LoadUnderGate(root);VerifyPolicy(root,old);if(sourceId!=null&&old.SourceId!=sourceId)throw new InvalidDataException("snapshot_budget_source_changed");if(limit.HasValue&&(old.LimitBytes!=limit||old.FreeReserveBytes!=reserve))throw new InvalidDataException("snapshot_budget_policy_changed");return true;}
  foreach(var p in Directory.EnumerateFileSystemEntries(root)){var name=Path.GetFileName(p);if(name!="OUTPUT-NONCE"&&name!="writer.lock")throw new InvalidDataException("snapshot_budget_existing_output_unknown");if(name!="writer.lock"){using var held=ProductCommitNamespace.PinFile(p);}}
  if(!Guid.TryParseExact(sourceId,"N",out _))throw new InvalidDataException("snapshot_budget_source_required");using var pin=new ProductNamespace.Pins(root,true);var state=new State(1,ProductNamespace.Identity(pin.Leaf,true),sourceId!,limit!.Value,reserve!.Value,0,0);using(var policy=new FileStream(Path.Combine(root,PolicyName),FileMode.CreateNew,FileAccess.Write,FileShare.None)){JsonSerializer.Serialize(policy,state);policy.Flush(true);}Persist(root,state,false);return true;
 }
 static void VerifyPolicy(string root,State state){using var file=ProductCommitNamespace.PinFile(Path.Combine(root,PolicyName));if(file.Length>4096)throw new InvalidDataException("snapshot_budget_unknown");var policy=JsonSerializer.Deserialize<State>(file);if(policy!=state with{ReservedBytes=0,Reservations=0})throw new InvalidDataException("snapshot_budget_policy_changed");}
 static void Persist(string root,State state,bool replace){var bytes=JsonSerializer.SerializeToUtf8Bytes(state);var temp=Path.Combine(root,"snapshot-budget-pending-"+Guid.NewGuid().ToString("N")+".json");using(var f=new FileStream(temp,FileMode.CreateNew,FileAccess.Write,FileShare.None)){f.Write(bytes);f.Flush(true);}TestFault?.Invoke("before_budget_pointer");if(replace)File.Replace(temp,Path.Combine(root,Name),null,true);else File.Move(temp,Path.Combine(root,Name),false);TestFault?.Invoke("after_budget_pointer");if(LoadUnderGate(root)!=state)throw new InvalidDataException("snapshot_budget_readback");}
 // Preflight is read-only and does not consume/refund reservations. The exact-size
 // Reserve remains mandatory at write time because free space can change after scan.
 internal static void RequireBuildCapacity(State state,long free){if(state.ReservedBytes>=state.LimitBytes)throw new InvalidDataException("snapshot_write_budget_exceeded");if(free<0||free<=state.FreeReserveBytes)throw new InvalidDataException("snapshot_volume_free_reserve");}
 internal static void PreflightBuild(string root){RecoverableGenerationRetirement.RequireOrdinary();ProductOutputPrivacy.Require(root);using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,false,CancellationToken.None);var state=LoadUnderGate(root);VerifyPolicy(root,state);RequireBuildCapacity(state,Available(root));}
 internal static void Reserve(string root,long bytes){if(bytes<=0)throw new InvalidDataException("snapshot_budget_length");RecoverableGenerationRetirement.RequireOrdinary();ProductOutputPrivacy.Require(root);using var parents=new ProductCommitNamespace.Parents(root);using var gate=ProductCommitNamespace.Gate(root,false,CancellationToken.None);var old=LoadUnderGate(root);VerifyPolicy(root,old);
  if(bytes>old.LimitBytes-old.ReservedBytes)throw new InvalidDataException("snapshot_write_budget_exceeded");long free=Available(root);if(free<0||free<old.FreeReserveBytes||bytes>free-old.FreeReserveBytes)throw new InvalidDataException("snapshot_volume_free_reserve");
  var next=old with{ReservedBytes=checked(old.ReservedBytes+bytes),Reservations=checked(old.Reservations+1)};// Immutable sequence witness prevents a stale/replayed pointer from granting bytes twice.
  // A crash before pointer advance becomes an explicit unresolved reservation, never a refund.
  var receipt=Path.Combine(root,"snapshot-budget-reservation-"+next.Reservations.ToString(System.Globalization.CultureInfo.InvariantCulture)+".json");
  using(var f=new FileStream(receipt,FileMode.CreateNew,FileAccess.Write,FileShare.None)){JsonSerializer.Serialize(f,next);f.Flush(true);}
  Persist(root,next,true);TestFault?.Invoke("after_budget_reservation");
 }

 // A compound output has a lifetime writer lease. Enforce its limit against
 // the files it still holds, including interrupted writes and the staged base.
 internal static void RequireRetainedCapacity(string root,long bytes)
 {
  if(bytes<=0)throw new InvalidDataException("snapshot_budget_length");
  RecoverableGenerationRetirement.RequireOrdinary();
  ProductOutputPrivacy.Require(root);
  using var parents=new ProductCommitNamespace.Parents(root);
  using var gate=ProductCommitNamespace.Gate(root,false,CancellationToken.None);
  var policy=LoadUnderGate(root);
  VerifyPolicy(root,policy);
  long remaining=policy.LimitBytes;
  foreach(var path in Directory.EnumerateFiles(root))
  {
   string ext=Path.GetExtension(path);
   if(!ext.Equals(".idx",StringComparison.OrdinalIgnoreCase)&&!ext.Equals(".delta",StringComparison.OrdinalIgnoreCase)
      &&!path.EndsWith(".idx.tmp",StringComparison.OrdinalIgnoreCase))continue;
   using var file=ProductCommitNamespace.PinFile(path);
   if(file.Length>remaining)throw new InvalidDataException("snapshot_retained_budget_exceeded");
   remaining-=file.Length;
  }
  if(bytes>remaining)throw new InvalidDataException("snapshot_retained_budget_exceeded");
  long free=Available(root);
  if(free<policy.FreeReserveBytes||bytes>free-policy.FreeReserveBytes)throw new InvalidDataException("snapshot_volume_free_reserve");
 }
}
