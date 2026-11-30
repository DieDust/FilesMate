using System.Text.Json;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.DriveMonitoring;
// Data-only SourceRecord v1, compatible with the Rust record. No process or scan authority.
internal sealed record ProductSourceRecord(string SourceId,string Generation,string Root,string Guid,uint Serial,UInt128 RootId,string SnapshotPath,string Hash,ulong Journal,long Cursor){
internal static CompoundSourceRecord LoadCompatible(Stream input)=>CompoundSourceRecord.Load(input);
static void Keys(JsonElement x,params string[] allowed){if(x.ValueKind!=JsonValueKind.Object)throw new InvalidDataException("source_record_invalid");var seen=new HashSet<string>();foreach(var p in x.EnumerateObject())if(!allowed.Contains(p.Name)||!seen.Add(p.Name))throw new InvalidDataException("source_record_invalid");}
static string Str(JsonElement x,string key)=>x.GetProperty(key).GetString()??throw new InvalidDataException("source_record_invalid");
static bool Hex(string x,int n)=>x.Length==n&&x.All(Uri.IsHexDigit);
static void GenerationValid(JsonElement g){Keys(g,"generation","snapshot_path","snapshot_sha256","journal_id","applied_usn");if(!Hex(Str(g,"generation"),32)||!Path.IsPathFullyQualified(Str(g,"snapshot_path"))||!Hex(Str(g,"snapshot_sha256"),64)||g.GetProperty("applied_usn").GetInt64()<0)throw new InvalidDataException("source_record_invalid");_ = g.GetProperty("journal_id").GetUInt64();}
internal static ProductSourceRecord Load(string path){using var f=new FileStream(path,FileMode.Open,FileAccess.Read,FileShare.Read);return LoadVerifiedStream(f);}
internal static ProductSourceRecord LoadVerifiedStream(Stream f){if(!f.CanRead||!f.CanSeek||f.Length>16384)throw new InvalidDataException("source_record_large");f.Position=0;using var d=JsonDocument.Parse(f,new JsonDocumentOptions{MaxDepth=8});var r=d.RootElement;Keys(r,"schema","source_id","identity","current","previous");var i=r.GetProperty("identity");Keys(i,"root_path","volume_guid","volume_serial","root_file_id");var g=r.GetProperty("current");GenerationValid(g);var id=UInt128.Parse(i.GetProperty("root_file_id").GetRawText(),System.Globalization.CultureInfo.InvariantCulture);var guid=Str(i,"volume_guid");if(r.GetProperty("schema").GetInt32()!=1||!Hex(Str(r,"source_id"),32)||!Path.IsPathFullyQualified(Str(i,"root_path"))||id==0||!guid.StartsWith(@"\\?\Volume{")||!guid.EndsWith(@"}\")||!System.Guid.TryParseExact(guid[11..^2],"D",out _))throw new InvalidDataException("source_record_invalid");
if(r.TryGetProperty("previous",out var old)&&old.ValueKind!=JsonValueKind.Null){GenerationValid(old);if(Str(old,"generation")==Str(g,"generation")||StringComparer.OrdinalIgnoreCase.Equals(Path.GetFullPath(Str(old,"snapshot_path")),Path.GetFullPath(Str(g,"snapshot_path"))))throw new InvalidDataException("source_record_invalid");}
return new(Str(r,"source_id"),Str(g,"generation"),Path.GetFullPath(Str(i,"root_path")),guid,i.GetProperty("volume_serial").GetUInt32(),id,Path.GetFullPath(Str(g,"snapshot_path")),Str(g,"snapshot_sha256"),g.GetProperty("journal_id").GetUInt64(),g.GetProperty("applied_usn").GetInt64());}
internal void CheckFresh(){using var pins=new ProductNamespace.Pins(Root,true);var x=ProductNamespace.Identity(pins.Leaf,true);if(!StringComparer.OrdinalIgnoreCase.Equals(ProductNamespace.VolumeGuid(Root),Guid)||x.Serial32!=Serial||x.Id!=RootId)throw new InvalidDataException("source_identity_changed");}
internal void CheckSnapshot(Snapshot s){CheckSnapshotHeader(s);CheckFresh();}
internal void CheckSnapshotHeader(Snapshot s){if(s.VolumeSerialNumber!=Serial||s.RootId!=RootId||s.JournalId!=Journal||s.NextUsn!=Cursor||!StringComparer.OrdinalIgnoreCase.Equals(Path.GetFullPath(s.SourceRoot),Root))throw new InvalidDataException("snapshot_header_mismatch");}
internal static (ProductSourceRecord Current,ProductSourceRecord? Previous) LoadCommit(Stream stream){
 if(!stream.CanSeek||stream.Length>16384)throw new InvalidDataException("source_record_large");stream.Position=0;
 using var bytes=new MemoryStream();stream.CopyTo(bytes);bytes.Position=0;var current=LoadVerifiedStream(bytes);
 using var document=JsonDocument.Parse(bytes.ToArray());if(!document.RootElement.TryGetProperty("previous",out var p)||p.ValueKind==JsonValueKind.Null)return(current,null);
 var node=System.Text.Json.Nodes.JsonNode.Parse(bytes.ToArray())!.AsObject();node["current"]=System.Text.Json.Nodes.JsonNode.Parse(p.GetRawText());node["previous"]=null;
 using var oldBytes=new MemoryStream(System.Text.Encoding.UTF8.GetBytes(node.ToJsonString()));var previous=LoadVerifiedStream(oldBytes);
 if(previous.SourceId!=current.SourceId||previous.Root!=current.Root||previous.Guid!=current.Guid||previous.Serial!=current.Serial||previous.RootId!=current.RootId||previous.Journal!=current.Journal||previous.Cursor>current.Cursor||previous.Generation==current.Generation)throw new InvalidDataException("commit_lineage");
 return(current,previous);
}

}
