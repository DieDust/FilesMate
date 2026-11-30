using System.Text.Json.Serialization;
namespace Lertaro.Core.DriveMonitoring;
// Fixed initial restore tuple; never replaced by later persistence checkpoints.
internal sealed record CompoundProtocolBinding(
 [property:JsonPropertyName("source_id")]string SourceId,
 [property:JsonPropertyName("identity")]CompoundProtocolBinding.SourceIdentity Identity,
 [property:JsonPropertyName("generation")]string Generation,
 [property:JsonPropertyName("base_path")]string BasePath,
 [property:JsonPropertyName("base_sha256")]string BaseSha256,
 [property:JsonPropertyName("base_usn")]long BaseUsn,
 [property:JsonPropertyName("journal_id")]ulong JournalId,
 [property:JsonPropertyName("applied_usn")]long AppliedUsn,
 [property:JsonPropertyName("delta")]CompoundProtocolBinding.DeltaIdentity? Delta)
{
 internal sealed record SourceIdentity([property:JsonPropertyName("root_path")]string Root,[property:JsonPropertyName("volume_guid")]string Guid,[property:JsonPropertyName("volume_serial")]uint Serial,[property:JsonPropertyName("root_file_id")]UInt128 RootId);
 internal sealed record DeltaIdentity([property:JsonPropertyName("path")]string Path,[property:JsonPropertyName("sha256")]string Hash,[property:JsonPropertyName("journal_id")]ulong Journal,[property:JsonPropertyName("applied_usn")]long Cursor);
 internal static CompoundProtocolBinding From(CompoundSourceRecord r)
 {var b=r.Baseline;return new(b.SourceId,new(b.Root,b.Guid,b.Serial,b.RootId),r.Generation,b.SnapshotPath,b.Hash,b.Cursor,b.Journal,r.AppliedCursor,r.DeltaPath==null?null:new(r.DeltaPath,r.DeltaHash!,b.Journal,r.AppliedCursor));}
}
