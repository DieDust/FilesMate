using Lertaro.Core.DriveMonitoring;
using System.Buffers.Binary;
using System.Diagnostics;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text.Json;
using Lertaro.Core;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Delta;
using Lertaro.Core.IndexV2.Persistence;
using Lertaro.Core.IndexV2.Search;
using Lertaro.Core.Wire;
using Microsoft.Win32.SafeHandles;

try { await Run(args); return 0; }
catch(Exception e){var known=new[]{"snapshot_hash","source_record_invalid","source_record_large","source_identity_changed","snapshot_header_mismatch","endpoint_invalid"};var code=known.Contains(e.Message)?e.Message:e is FileNotFoundException?"snapshot_missing":e is UnauthorizedAccessException?"access_denied":"source_start_or_protocol_failed";Console.Error.WriteLine(JsonSerializer.Serialize(new{error=code,type=e.GetType().Name,oscode=e is System.ComponentModel.Win32Exception w?w.NativeErrorCode:0}));return 1;}
static async Task Run(string[] args){
if(args.Length==1&&args[0]=="--source-record-self-test"){SourceBinding.SelfTest();Native.EndpointSelfTest();return;}
// Isolated ordinary-permission immutable snapshot companion. No scan, service or writer.
bool compound=args.Length==6&&args[0]=="--source-compound-host"&&(args[5]=="counts:none"||args[5]=="counts:authorized");
bool committed=args.Length==4&&args[0]=="--source-commit-host";
bool recorded=args.Length==4&&args[0]=="--source-record-host";
if(!compound&&!recorded&&!committed&&(args.Length!=5||args[0]!="--snapshot-host"))throw new ArgumentException("explicit snapshot mode required");
using var user=System.Security.Principal.WindowsIdentity.GetCurrent();
if(new System.Security.Principal.WindowsPrincipal(user).IsInRole(System.Security.Principal.WindowsBuiltInRole.Administrator))throw new UnauthorizedAccessException("ordinary host required");
using var committedReader=committed?ProductCommitResolver.Open(args[1],true,true,CancellationToken.None):null;
using var compoundReader=compound?ProductCommitResolver.OpenStaticCompound(args[1],args[2],CancellationToken.None):null;
using var recordPins=recorded?new Native.SnapshotPins(Path.GetFullPath(args[1])):null;
var basis=compoundReader?.Record.Baseline??committedReader?.Record;
var record=recorded?SourceBinding.Load(args[1]):basis is {} r?new SourceBinding(r.SourceId,r.Generation,r.Root,r.Guid,r.Serial,r.RootId,r.SnapshotPath,r.Hash,r.Journal,r.Cursor):null;
var snap=record?.SnapshotPath??Path.GetFullPath(args[1]);var endpoint=args[compound?3:2];var parent=int.Parse(args[compound?4:3]);var expectedHash=record?.Hash??args[4];
if(!Path.IsPathFullyQualified(snap)||expectedHash.Length!=64||!expectedHash.All(Uri.IsHexDigit))throw new InvalidDataException("source_record_invalid");
if(!Native.ValidEndpoint(endpoint))throw new InvalidDataException("endpoint_invalid");
using var sourcePins=record==null?null:new Native.SnapshotPins(record.Root,true);
record?.CheckFresh();
using var compoundRoot=compound?new ProductNamespace.Pins(record!.Root,true):null;
using var ordinary=compound?new FilesMate.Lertaro.ProductContract.OrdinaryPipeVisibility(checked((uint)parent),user.User!.Value,record!.Root,ProductNamespace.Identity(compoundRoot!.Leaf,true).Serial64,record.RootId):null;
Logger.MinimumLevel=(LogLevel)(-1);
// Keep the exact verified file immutable for the lifetime of its mapped snapshot.
using var namespacePins=committed||compound?null:new Native.SnapshotPins(snap);
using var snapshotPin=committed||compound?null:new FileStream(snap,FileMode.Open,FileAccess.Read,FileShare.Read);
var actualHash=basis!=null?basis.Hash:Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(snapshotPin!));
if(!actualHash.Equals(expectedHash,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("snapshot_hash");
using var snapshot=committed||compound?null:Snapshot.Open(snap);
if(snapshot!=null)record?.CheckSnapshot(snapshot);
using var committedLive=committedReader?.TakeOwnedScope();using var legacyLive=committed||compound?null:new LiveIndex(snapshot!);var live=compoundReader?.Live??committedLive?.Live??legacyLive!;
using var stop=new CancellationTokenSource();object gate=new();
bool aggregate=compound&&args[5]=="counts:authorized";var counts=aggregate?live.GetCounts():((int Files,int Dirs)?)null;
long? loaded=aggregate?checked(new FileInfo(record!.SnapshotPath).Length+new FileInfo(compoundReader!.Record.DeltaPath!).Length):null;
var server=Serve();Console.WriteLine(JsonSerializer.Serialize(new{ready=true,pid=Environment.ProcessId,revision=live.Revision,endpoint,snapshot_only=true,continuous_observer=false,snapshot_sha256=actualHash,source_id=record?.SourceId,generation=compoundReader?.Record.Generation??record?.Generation,root_file_id=record?.RootId.ToString(),volume_guid=record?.Guid,volume_serial=record?.Serial,source_record_path=compound?compoundReader!.Record.DeltaPath+".source.json":committedReader?.SelectedRecordPath,source_authority_path=compoundReader?.AuthorityPath??committedReader?.AuthorityPath,source_authority_sha256=compoundReader?.AuthoritySha256??committedReader?.AuthoritySha256,compound_binding=compound?CompoundProtocolBinding.From(compoundReader!.Record):null,telemetry_scope=aggregate?"ordinary_visible_authorized_counts":"ordinary_visible_unaggregated",indexed_files=counts?.Files,indexed_directories=counts?.Dirs,loaded_index_bytes=loaded,verified_previous_fallback=committedReader?.FellBack??false}));Console.Out.Flush();
while(await Console.In.ReadLineAsync() is {} cmd){if(cmd=="stop")break;throw new ArgumentException("read-only control command");}
stop.Cancel();try{await server;}catch(OperationCanceledException){}Console.WriteLine("{\"server_stopped\":true}");
async Task Serve(){while(!stop.IsCancellationRequested){using var pipe=new NamedPipeServerStream(endpoint,PipeDirection.InOut,1,PipeTransmissionMode.Byte,PipeOptions.Asynchronous|PipeOptions.CurrentUserOnly);await pipe.WaitForConnectionAsync(stop.Token);if(!Native.GetNamedPipeClientProcessId(pipe.SafePipeHandle,out var pid)||pid!=parent)continue;using var request=new CancellationTokenSource(TimeSpan.FromSeconds(5));using var linked=CancellationTokenSource.CreateLinkedTokenSource(request.Token,stop.Token);var ct=linked.Token;try{
var header=new byte[16];await pipe.ReadExactlyAsync(header,ct);if(!header.AsSpan(0,4).SequenceEqual("LQH1"u8))continue;var revision=BinaryPrimitives.ReadInt64LittleEndian(header.AsSpan(4));int length=BinaryPrimitives.ReadInt32LittleEndian(header.AsSpan(12));if(length<13||length>65536)continue;var bytes=new byte[length];await pipe.ReadExactlyAsync(bytes,ct);
// Reject writes before invoking the general upstream decoder.
if(BinaryPrimitives.ReadInt32LittleEndian(bytes)!=0x51504c53||BinaryPrimitives.ReadInt32LittleEndian(bytes.AsSpan(4))!=12||BinaryPrimitives.ReadInt32LittleEndian(bytes.AsSpan(8))!=length-12||(bytes[12]!=5&&bytes[12]!=1&&bytes[12]!=(byte)SearchRequestId.ProductBoundSearchDir)){await Reply(2,live.Revision,null);continue;}
ordinary?.AuthenticateRequest(pipe);using var input=new MemoryStream(bytes);var message=await SearchRequestBinarySerializer.ReadSearchRequestAsync(input,ct);
if(message.Id==SearchRequestId.Status){if(input.Position!=input.Length||length!=13){await Reply(2,live.Revision,null);continue;}using var empty=new MemoryStream();await SearchResponseBinarySerializer.WriteHeaderAsync(empty,ct);await SearchResponseBinarySerializer.WriteEndAsync(empty,ct);lock(gate){Reply(0,live.Revision,empty.ToArray()).GetAwaiter().GetResult();}continue;}
if(input.Position!=input.Length||message.Limit<1||message.Limit>1000||message.AppLimit!=0||message.Query is not {Length:>0 and <=256}||!ProductFilenameQuery.TryParse(message.Query,out var filenameQuery)||message.DisabledAliasComponents?.Count>0||!string.IsNullOrEmpty(message.FileNameFilter)||message.OrFirstPrecedence||(int)message.Category!=0){await Reply(2,live.Revision,null);continue;}
bool scoped=message.Id==SearchRequestId.ProductBoundSearchDir;
if(scoped&&(!ProductFilenameQuery.ValidScopePath(message.DirectoryFilter)||ordinary!=null&&!ordinary.FilterPaths(pipe,new[]{message.DirectoryFilter!}).Contains(message.DirectoryFilter!,StringComparer.OrdinalIgnoreCase))){await Reply(5,live.Revision,null);continue;}
bool resolved=true;List<SearchResult> rows=new();long accepted;lock(gate){accepted=live.Revision;if(revision==accepted){SearchContext.FuzzyMatchEnabled=!message.ExactMatch;if(scoped)resolved=filenameQuery.SearchInDirectory(live,message.DirectoryFilter!,message.DirectoryVolume,message.DirectoryObject,message.Limit,rows.Add,ct);else filenameQuery.Search(live,message.Limit,rows.Add,ct);}}
if(revision!=accepted){await Reply(1,accepted,null);continue;}
if(!resolved){await Reply(5,accepted,null);continue;}
if(ordinary!=null){var allowed=ordinary.FilterPaths(pipe,rows.Select(r=>r.Path).ToArray()).ToHashSet(StringComparer.OrdinalIgnoreCase);rows.RemoveAll(r=>!allowed.Contains(r.Path));}
using var body=new MemoryStream();await SearchResponseBinarySerializer.WriteHeaderAsync(body,ct);foreach(var row in rows)await SearchResponseBinarySerializer.WriteFileResultAsync(body,row,ct);await SearchResponseBinarySerializer.WriteEndAsync(body,ct);
// Buffer everything first; a changed revision never gets an authoritative success header.
lock(gate){if(live.Revision!=accepted) Reply(1,live.Revision,null).GetAwaiter().GetResult();else Reply(0,accepted,body.ToArray()).GetAwaiter().GetResult();}
async Task Reply(int status,long rev,byte[]? body){var h=new byte[16];"LQH1"u8.CopyTo(h);BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(4),status);BinaryPrimitives.WriteInt64LittleEndian(h.AsSpan(8),rev);await pipe.WriteAsync(h,ct);if(body!=null)await pipe.WriteAsync(body,ct);await pipe.FlushAsync(ct);}
}catch(Exception e)when(e is IOException or OperationCanceledException or InvalidDataException or UnauthorizedAccessException){/* One connection has no authority after failure; never retry a mutation. */}}}

static void Check(bool value,string why){if(!value)throw new InvalidOperationException(why);}

}
static class Native {
internal static bool ValidEndpoint(string endpoint){
const string qa="FilesMate-Lertaro-QA-",normal="FilesMate-Lertaro-";
var suffix=endpoint.StartsWith(qa,StringComparison.Ordinal)?endpoint[qa.Length..]:endpoint.StartsWith(normal,StringComparison.Ordinal)?endpoint[normal.Length..]:"";
return Guid.TryParseExact(suffix,"N",out _);
}
internal static void EndpointSelfTest(){
const string id="0123456789abcdef0123456789abcdef";
if(!ValidEndpoint("FilesMate-Lertaro-QA-"+id)||!ValidEndpoint("FilesMate-Lertaro-"+id)||ValidEndpoint("FilesMate-Lertaro--"+id)||ValidEndpoint("LertaroPipe")||ValidEndpoint("FilesMate-Lertaro-"+id[..31]))throw new InvalidDataException("endpoint_contract_failed");
Console.WriteLine("{\"endpoint_contract_cases\":5,\"passed\":true}");
}

[DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]static extern SafeFileHandle CreateFileW(string path,uint access,uint share,IntPtr security,uint creation,uint flags,IntPtr template);
internal sealed class SnapshotPins:IDisposable {
readonly List<SafeFileHandle> handles=new();
internal SnapshotPins(string leaf,bool directory=false){try{var chain=new List<string>();for(string? p=Path.GetDirectoryName(leaf);p!=null;p=Path.GetDirectoryName(p.TrimEnd('\\'))){chain.Add(p);if(p.Length<=3)break;}chain.Reverse();foreach(var p in chain)Pin(p,true);Pin(leaf,directory);}catch{Dispose();throw;}}
void Pin(string path,bool directory){var h=CreateFileW(path,0,directory?3u:1u,IntPtr.Zero,3,0x02000000|0x00200000,IntPtr.Zero);if(h.IsInvalid){var e=Marshal.GetLastWin32Error();h.Dispose();throw new System.ComponentModel.Win32Exception(e);}if(!GetFileInformationByHandle(h,out var info)){var e=Marshal.GetLastWin32Error();h.Dispose();throw new System.ComponentModel.Win32Exception(e);}if((info.Attr&0x400)!=0||((info.Attr&0x10)!=0)!=directory){h.Dispose();throw new IOException("snapshot_namespace_kind");}handles.Add(h);}
public void Dispose(){for(int i=handles.Count-1;i>=0;i--)handles[i].Dispose();handles.Clear();}
}

[StructLayout(LayoutKind.Sequential)] struct Id128 {public ulong Volume,Low,High;}
[DllImport("kernel32.dll",SetLastError=true)] static extern bool GetFileInformationByHandleEx(SafeFileHandle h,int cls,out Id128 data,uint size);
[DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool GetVolumePathNameW(string path,System.Text.StringBuilder result,uint size);
[DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool GetVolumeNameForVolumeMountPointW(string mount,System.Text.StringBuilder result,uint size);
internal static (string Guid,uint Serial,UInt128 Id) SourceIdentity(string root){
using var h=CreateFileW(root,0,3,IntPtr.Zero,3,0x02000000|0x00200000,IntPtr.Zero);
if(h.IsInvalid||!GetFileInformationByHandle(h,out var info)||!GetFileInformationByHandleEx(h,18,out var id,24))throw new IOException("source_identity_unavailable");
if((info.Attr&0x410)!=0x10)throw new IOException("source_identity_kind");
var mount=new System.Text.StringBuilder(32768);var guid=new System.Text.StringBuilder(128);
if(!GetVolumePathNameW(root,mount,32768)||!GetVolumeNameForVolumeMountPointW(mount.ToString(),guid,128))throw new IOException("source_identity_unavailable");
return(guid.ToString(),info.Volume,((UInt128)id.High<<64)|id.Low);
}
[DllImport("kernel32.dll",SetLastError=true)]internal static extern bool GetNamedPipeServerProcessId(SafePipeHandle pipe,out uint pid);
[DllImport("kernel32.dll",SetLastError=true)]internal static extern bool GetNamedPipeClientProcessId(SafePipeHandle pipe,out uint pid);
[StructLayout(LayoutKind.Sequential)]struct Info{public uint Attr;public System.Runtime.InteropServices.ComTypes.FILETIME C,A,W;public uint Volume,SizeHigh,SizeLow,Links,IdHigh,IdLow;}
[DllImport("kernel32.dll",SetLastError=true)]static extern bool GetFileInformationByHandle(SafeFileHandle file,out Info info);
internal static (uint,uint,uint) Identity(string path){using var f=File.OpenHandle(path,FileMode.Open,FileAccess.Read,FileShare.ReadWrite|FileShare.Delete);if(!GetFileInformationByHandle(f,out var i))throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());return(i.Volume,i.IdHigh,i.IdLow);}
}


