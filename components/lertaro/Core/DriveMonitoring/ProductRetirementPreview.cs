using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.Win32.SafeHandles;
namespace Lertaro.Core.DriveMonitoring;
[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed record ProductRetirementPreviewRequest(int schema,string source_id,string output_path,int max_entries,string request_nonce);
public sealed record ProductRetirementPreviewItem(string generation,string index_path,string audit_path,long logical_bytes,long allocation_bytes,long index_logical_bytes,long index_allocation_bytes,long audit_logical_bytes,long audit_allocation_bytes,string compression_state,bool identity_verified,bool content_verified,string reader_state,string state);
public sealed record ProductRetirementPreviewResponse(int schema,string request_nonce,string? output_identity,string? authority_sha,string? current_generation,string? previous_generation,DateTimeOffset observed_utc,string state,string? code,bool truncated,ProductRetirementPreviewItem[] items);
public static class ProductRetirementPreview {
 [StructLayout(LayoutKind.Sequential)]struct Standard {internal long Allocation,End;internal uint Links;internal byte Delete,Directory;}
 [StructLayout(LayoutKind.Sequential)]struct Tags {internal uint Attributes,Tag;}
 [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandleEx(SafeFileHandle h,int c,out Standard data,uint n);
 [DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandleEx(SafeFileHandle h,int c,out Tags data,uint n);
 static string Digest(string p,int cap){using var f=ProductCommitNamespace.PinFile(p);if(f.Length>cap)throw new InvalidDataException("preview_metadata_size");return Convert.ToHexString(SHA256.HashData(f));}
 static ProductRetirementPreviewResponse Empty(ProductRetirementPreviewRequest q,string state,string code)=>new(1,q.request_nonce,null,null,null,null,DateTimeOffset.UtcNow,state,code,code=="archive_limit",[]);
 internal static ProductRetirementPreviewResponse Capture(ProductRetirementPreviewRequest q,CancellationToken cancel,Action? afterInfo=null){
  var held=new List<FileStream>();
  try{
   if(q.schema!=1||q.max_entries<1||q.max_entries>64||!Guid.TryParseExact(q.source_id,"N",out _)||!Guid.TryParseExact(q.request_nonce,"N",out _)||string.IsNullOrEmpty(q.output_path))return Empty(q,"blocked","invalid_request");
   RecoverableGenerationRetirement.RequireOrdinary();var root=ProductNamespace.LocalPath(q.output_path);ProductOutputPrivacy.Require(root);ProductRetirementSafety.RequireKnown(root);using var parents=new ProductCommitNamespace.Parents(root);using var rootPin=new ProductNamespace.Pins(root,true);var rootId=ProductNamespace.Identity(rootPin.Leaf,true);
   ProductSourceRecord current;ProductSourceRecord? previous;string authority,ledger;var selected=new List<(RecoverableGenerationRetirement.Ticket Ticket,string Index,string Audit)>();
   using(var gate=ProductCommitNamespace.Gate(root,false,cancel)){
    using(var f=ProductCommitNamespace.PinFile(Path.Combine(root,ProductCommitNamespace.CommitName))){if(f.Length>16384)throw new InvalidDataException("preview_metadata_size");authority=Convert.ToHexString(SHA256.HashData(f));f.Position=0;(current,previous)=ProductSourceRecord.LoadCommit(f);}
    if(current.SourceId!=q.source_id)return Empty(q,"blocked","source_mismatch");ledger=Digest(Path.Combine(root,"ownership-ledger.json"),2*1024*1024);
    foreach(var t in ProductGenerationOwnershipLedger.LoadArchivedUnderGate(root,cancel,q.max_entries)){
     if(t.Record.Generation==current.Generation||t.Record.Generation==previous?.Generation||
         RecoverableGenerationRetirement.WasReclaimedUnderGate(t))continue;
     var locations=RecoverableGenerationRetirement.PreviewLocationsUnderGate(t);selected.Add((t,locations.Index,locations.Audit));
    }
   }
   var items=new List<ProductRetirementPreviewItem>();
   foreach(var x in selected){
    cancel.ThrowIfCancellationRequested();var index=ProductCommitNamespace.PinFile(x.Index);held.Add(index);var audit=ProductCommitNamespace.PinFile(x.Audit);held.Add(audit);
    if(index.Length!=x.Ticket.Index.Bytes||audit.Length!=x.Ticket.Audit.Bytes||ProductNamespace.Identity(index.SafeFileHandle,false)!=x.Ticket.Index.Identity||ProductNamespace.Identity(audit.SafeFileHandle,false)!=x.Ticket.Audit.Identity)throw new InvalidDataException("preview_identity");
    if(!GetFileInformationByHandleEx(index.SafeFileHandle,1,out Standard info,(uint)Marshal.SizeOf<Standard>())||!GetFileInformationByHandleEx(index.SafeFileHandle,9,out Tags tags,(uint)Marshal.SizeOf<Tags>()))throw new IOException("preview_info");
    if(info.Links!=1||info.Delete!=0||info.Directory!=0||info.End!=index.Length||info.Allocation<0||(tags.Attributes&0x400)!=0)throw new InvalidDataException("preview_identity");
    if(!GetFileInformationByHandleEx(audit.SafeFileHandle,1,out Standard ai,(uint)Marshal.SizeOf<Standard>())||!GetFileInformationByHandleEx(audit.SafeFileHandle,9,out Tags at,(uint)Marshal.SizeOf<Tags>()))throw new IOException("preview_info");
    if(ai.Links!=1||ai.Delete!=0||ai.Directory!=0||ai.End!=audit.Length||ai.Allocation<0||(at.Attributes&0x400)!=0)throw new InvalidDataException("preview_identity");
    items.Add(new(x.Ticket.Record.Generation,x.Index,x.Audit,checked(index.Length+audit.Length),checked(info.Allocation+ai.Allocation),index.Length,info.Allocation,audit.Length,ai.Allocation,(tags.Attributes&0x800)!=0?"compressed":"uncompressed",true,false,"not_checked","retained_history"));
   }
   afterInfo?.Invoke();cancel.ThrowIfCancellationRequested();
   using(var gate=ProductCommitNamespace.Gate(root,false,cancel)){
    ProductRetirementSafety.RequireKnown(root);
    if(ProductNamespace.Identity(rootPin.Leaf,true)!=rootId||Digest(Path.Combine(root,ProductCommitNamespace.CommitName),16384)!=authority||Digest(Path.Combine(root,"ownership-ledger.json"),2*1024*1024)!=ledger)return Empty(q,"stale","refresh_required");
    foreach(var x in selected){var locations=RecoverableGenerationRetirement.PreviewLocationsUnderGate(x.Ticket);if(locations.Index!=x.Index||locations.Audit!=x.Audit)return Empty(q,"stale","refresh_required");}
   }
   return new(1,q.request_nonce,rootId.ToString(),authority,current.Generation,previous?.Generation,DateTimeOffset.UtcNow,"ready",null,false,items.ToArray());
  }catch(OperationCanceledException){return Empty(q,"blocked","cancelled");}
   catch(InvalidDataException e){return Empty(q,"blocked",e.Message=="ledger_archive_page_limit"?"archive_limit":"unverified_metadata");}
   catch(Exception){return Empty(q,"blocked","unavailable_or_unknown");}
  finally{foreach(var f in held)f.Dispose();}
 }
 public static async Task<int> RunAsync(){
  try{using var deadline=new CancellationTokenSource(TimeSpan.FromSeconds(10));using var input=Console.OpenStandardInput();using var b=new MemoryStream();var buf=new byte[4096];int n;while((n=await input.ReadAsync(buf,deadline.Token))!=0){if(b.Length+n>8192)throw new InvalidDataException();b.Write(buf,0,n);}var bytes=b.ToArray();using var doc=JsonDocument.Parse(bytes);var keys=new HashSet<string>();foreach(var p in doc.RootElement.EnumerateObject())if(!keys.Add(p.Name))throw new InvalidDataException();var q=JsonSerializer.Deserialize<ProductRetirementPreviewRequest>(bytes)??throw new InvalidDataException();var result=Capture(q,deadline.Token);var output=JsonSerializer.SerializeToUtf8Bytes(result);if(output.Length>262144)throw new InvalidDataException();await Console.OpenStandardOutput().WriteAsync(output,deadline.Token);return 0;}
  catch{Console.Error.WriteLine("{\"stage\":\"preview\",\"code\":\"invalid_request_or_transport\"}");return 3;}
 }
}
internal static partial class RecoverableGenerationRetirement {
 internal static (string Index,string Audit) PreviewLocationsUnderGate(Ticket ticket){if(InspectIntentUnderGate(ticket)!="quarantined")throw new InvalidDataException("preview_retirement_unknown");var i=LoadIntent(ticket);return(i.IndexTo,i.AuditTo);}
}
