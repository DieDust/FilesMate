using System.Security.AccessControl;
using System.Globalization;
namespace Lertaro.Core.DriveMonitoring;
// Only authenticated launch/capture code creates this scope. No record or query grants it.
internal sealed record ProductSelectedOutput(string Parent,ulong Serial64,UInt128 Id,string Output,string? ExistingOutput,bool IsContainer=false,string? Nonce=null) {
 [ThreadStatic]static ProductSelectedOutput? current;
 static bool Same(string a,string b)=>StringComparer.OrdinalIgnoreCase.Equals(a.TrimEnd('\\'),b.TrimEnd('\\'));
 internal static ProductSelectedOutput? Parse(string? parent,ulong? serial,string? id,string output,string? record,bool isContainer=false,string? nonce=null){
  if(parent==null&&serial==null&&id==null){if(isContainer||nonce!=null)throw new InvalidDataException("selected_output_parent_invalid");return null;}
  if(parent==null||serial==null||id==null||!UInt128.TryParse(id,NumberStyles.None,CultureInfo.InvariantCulture,out var parsed)||parsed==0)throw new InvalidDataException("selected_output_parent_invalid");
  if(ProductNamespace.LocalPath(parent)!=parent)throw new InvalidDataException("selected_output_parent_invalid");
  if(isContainer){if(!Guid.TryParseExact(nonce,"N",out var n)||n==Guid.Empty||!Guid.TryParseExact(Path.GetFileName(parent),"N",out _))throw new InvalidDataException("selected_output_parent_invalid");}else if(nonce!=null)throw new InvalidDataException("selected_output_parent_invalid");
  ValidateChild(parent,output);string? existing=null;
  if(record!=null){var candidate=Path.GetDirectoryName(ProductNamespace.LocalPath(record))!;if(!ProductOutputPrivacy.IsLocal(candidate)){ValidateChild(parent,candidate);existing=candidate;}}
  return new(parent,serial.Value,parsed,output,existing,isContainer,nonce);
 }
 static void ValidateChild(string parent,string path){var full=ProductNamespace.LocalPath(path);var leaf=Path.GetFileName(full);if(full!=path||!Same(Path.GetDirectoryName(full)??"",parent)||!Guid.TryParseExact(leaf,"N",out var g)||g==Guid.Empty||g.ToString("N")!=leaf)throw new InvalidDataException("selected_output_child_invalid");}
 internal IDisposable Enter(){RecoverableGenerationRetirement.RequireOrdinary();var pins=new ProductPrivateOutput.Lease(Parent);try{using var root=new ProductNamespace.Pins(Parent,true);var actual=ProductNamespace.Identity(root.Leaf,true);if(actual.Serial64!=Serial64||actual.Id!=Id)throw new InvalidDataException("selected_output_parent_changed");var drive=new DriveInfo(Path.GetPathRoot(Parent)!);if(drive.DriveType!=DriveType.Fixed||!drive.DriveFormat.Equals("NTFS",StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("selected_output_parent_filesystem");if(IsContainer){ProductOutputPrivacy.RequireAcl(Parent);var acl=new DirectoryInfo(Parent).GetAccessControl();if(!acl.AreAccessRulesProtected)throw new InvalidDataException("private_output_unprotected");ProductOutputContainer.VerifyMarker(Parent,Nonce!);}
 var prior=current;current=this;return new Scope(pins,prior);}catch{pins.Dispose();throw;}}
 // Cold snapshots intentionally omit the container. Seed existing directory IDs
 // under the ordinary token so later writes do not rely on already-expired create USNs.
 internal UInt128[] CaptureDirectoryTopology(CancellationToken cancel=default){if(!IsContainer)throw new InvalidDataException("selected_output_container_required");var result=new List<UInt128>();var queue=new Queue<string>();queue.Enqueue(Parent);int scheduled=1;while(queue.TryDequeue(out var path)){cancel.ThrowIfCancellationRequested();using var pins=new ProductPrivateOutput.Lease(path);using var leaf=new ProductNamespace.Pins(path,true);var identity=ProductNamespace.Identity(leaf.Leaf,true);if(identity.Serial64!=Serial64)throw new InvalidDataException("selected_output_parent_changed");result.Add(identity.Id);if(result.Count>4096)throw new InvalidDataException("output_directory_budget");foreach(var child in Directory.EnumerateDirectories(path)){cancel.ThrowIfCancellationRequested();if(++scheduled>4096)throw new InvalidDataException("output_directory_budget");queue.Enqueue(child);}}return result.ToArray();}
 internal static bool Allows(string path)=>current is {} grant&&(Same(path,grant.Output)||(grant.ExistingOutput!=null&&Same(path,grant.ExistingOutput)));
 internal static string? StorageContainerFor(string output) =>
     current is {IsContainer:true} grant && Same(grant.Output, output) ? grant.Parent : null;
 internal IDisposable EnterHistoryChild(string path)
 {
  if(!IsContainer)throw new InvalidDataException("selected_output_container_required");
  ValidateChild(Parent,path);
  return (this with {Output=path,ExistingOutput=null}).Enter();
 }
 sealed class Scope:IDisposable{readonly IDisposable pins;readonly ProductSelectedOutput? prior;bool disposed;internal Scope(IDisposable pins,ProductSelectedOutput? prior){this.pins=pins;this.prior=prior;}public void Dispose(){if(disposed)return;disposed=true;current=prior;pins.Dispose();}}
}
