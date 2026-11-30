using System.Text.Json;
namespace Lertaro.Core.DriveMonitoring;
// Versioned sidecar; raw SID and indexed names are never stored here.
internal sealed record ReadOnlySourceIdentity(string VolumeGuid,uint Serial,string RootFrn,string UserHash);
internal sealed record ReadOnlySourceCheckpoint(int Schema,ReadOnlySourceIdentity Identity,ulong JournalId,long AppliedCursor,string SnapshotSha256) {
 internal void Validate(ReadOnlySourceIdentity fresh,ulong journal,long first,long next,ulong snapshotJournal,long snapshotCursor,string snapshotHash){
 if(Schema!=1||Identity!=fresh)throw new InvalidDataException("source_identity_changed");
 if(JournalId!=journal||AppliedCursor<first||AppliedCursor>next)throw new InvalidDataException("journal_gap");
 if(JournalId!=snapshotJournal||AppliedCursor!=snapshotCursor||SnapshotSha256.Length!=64||!SnapshotSha256.All(Uri.IsHexDigit)||!SnapshotSha256.Equals(snapshotHash,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("checkpoint_snapshot_mismatch");
 }
 // Caller must retain verified QA parent pins. Never overwrites an old checkpoint or chooses a default path.
 internal void SaveNew(string explicitPath){using var file=new FileStream(explicitPath,FileMode.CreateNew,FileAccess.Write,FileShare.None);JsonSerializer.Serialize(file,this);file.Flush(flushToDisk:true);}
 internal static ReadOnlySourceCheckpoint Load(string explicitPath){using var file=new FileStream(explicitPath,FileMode.Open,FileAccess.Read,FileShare.Read);if(file.Length>16384)throw new InvalidDataException("checkpoint_size");return JsonSerializer.Deserialize<ReadOnlySourceCheckpoint>(file)??throw new InvalidDataException("checkpoint_empty");}
}
