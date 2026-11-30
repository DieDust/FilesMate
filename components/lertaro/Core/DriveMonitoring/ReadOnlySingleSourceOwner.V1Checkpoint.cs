using System.Security.Cryptography;
using Lertaro.Core.Indexer.Usn;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Delta;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.DriveMonitoring;

internal sealed partial class ReadOnlySingleSourceOwner
{
 // This limit bounds the extra objects copied for an immutable cut, not the index or total process memory.
 internal const int MaxCopiedOverlayEntries=32768;
 const int MaxMissedRebases=2;
 int missedRebases;
 long writtenRevision=-1;
 sealed class Frozen(Snapshot snapshot,DeltaOverlay overlay):IDisposable
 {
  internal readonly Snapshot Snapshot=snapshot;internal readonly DeltaOverlay Overlay=overlay;
  public void Dispose()=>Snapshot.Dispose();
 }
 // Run within the existing per-owner writer lock, ordinary impersonation and output quota scope.
 bool PersistV1(bool final)
 {
  bool pause=missedRebases>=MaxMissedRebases; var live=liveRevisionSource;
  while(true){
   using var writePause=pause?monitor.PauseReadOnlyMutations():null;
   Frozen? frozen=null;bool needsPause=false,write=false;long rev=-1;CompactionStamp stamp=default;
   (int Files,int Dirs) counts=default;
   try{
    monitor.RunReadOnlyCheckpoint(()=>{
     RequireV1Authority();
     lock(indexer.LockObj){var m=indexer._driveMetadata[drive];if(m.JournalWatermarkPinned)throw new InvalidOperationException("watermark_pinned");stamp=new(m.JournalId,m.NextUsn);}
     if(stamp.JournalId!=Published.JournalId||stamp.NextUsn<Published.Cursor)throw new InvalidDataException("checkpoint_cursor_regressed");
     int n=live.PendingChangeCount;
     if ((!final && n < UsnIndexerDurabilityExtensions.IdleCompactPendingThreshold) ||
         (n == 0 && stamp.NextUsn == Published.Cursor)) return;
     rev=live.Revision;if(rev==writtenRevision&&stamp.NextUsn==Published.Cursor)return;
     if(!pause&&n>MaxCopiedOverlayEntries){needsPause=true;return;}
     counts=live.GetCounts();
     if(!pause){frozen=live.Read((s,d)=>{var pinned=s.PinCompactionView();
       try{return new Frozen(pinned,d.CopyForCompaction(pinned));}catch{pinned.Dispose();throw;}});}
     write=true;
    });
    if(needsPause){pause=true;continue;}
    if(!write)return false;
    // No filesystem work, full-table copy, hash or new mapping validation holds the query gate.
    string next=allocateCheckpoint();
    if(!Path.IsPathFullyQualified(next)||File.Exists(next)||Directory.Exists(next)||StringComparer.OrdinalIgnoreCase.Equals(Path.GetFullPath(next),path))throw new InvalidDataException("checkpoint_destination");
    RequireV1Authority();
     if (frozen != null)
         WriteProductSnapshot(Compaction.BuildMergedStore(frozen.Snapshot, frozen.Overlay, stamp, compactMftRows: true), next);
     else
     {
         // Claims only the mutation barrier. Read lock allows concurrent ordinary queries.
         var store = live.Read((s, d) => {
             if (live.Revision != rev) throw new InvalidOperationException("checkpoint_barrier_changed");
             return Compaction.BuildMergedStore(s, d, stamp, compactMftRows: true);
         });
         WriteProductSnapshot(store, next);
     }
    using var pin=ProductCommitNamespace.PinFile(next);Snapshot? candidate=Snapshot.Open(next);
    try{
     if(candidate.JournalId!=stamp.JournalId||candidate.NextUsn!=stamp.NextUsn||candidate.TotalFiles!=counts.Files||candidate.TotalDirs!=counts.Dirs)throw new InvalidDataException("checkpoint_readback");
     string sha=Convert.ToHexString(SHA256.HashData(pin));string recordPath=next+".json";
     new ReadOnlySourceCheckpoint(1,durableIdentity,candidate.JournalId,candidate.NextUsn,sha).SaveNew(recordPath);
     RequireV1Authority();
     var record=publishSourceRecord?.Invoke(next,candidate.JournalId,candidate.NextUsn,sha);
     var committed=new PublishedGeneration(next,recordPath,candidate.JournalId,candidate.NextUsn,record?.Path,record?.Generation,pin.Length);
     monitor.RunReadOnlyCheckpoint(()=>{
      RequireV1Authority(); // Never install a snapshot for a different volume or failed monitor.
      bool installed=live.InstallCheckpointIfUnchanged(rev,candidate!);
      if(installed){candidate=null;missedRebases=0;}else if(pause){throw new InvalidOperationException("checkpoint_barrier_changed");}else{missedRebases++;}
      writtenRevision=rev;Volatile.Write(ref published,committed);
     });
    }finally{candidate?.Dispose();}
    return true;
   }finally{frozen?.Dispose();}
  }
 }
 static void WriteProductSnapshot(FileRecordStore store, string path)
 {
     try { SnapshotWriter.WriteProductBuild(store, path); }
     finally { store.ReleaseScanRows(); }
 }

 void RequireV1Authority(){if(!bindingValid()||monitor.ReadOnlyFailure!=null)throw new InvalidOperationException("checkpoint_authority_changed");}
}
