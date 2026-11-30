using Lertaro.Core.IndexV2.Delta;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.IndexV2;
public sealed partial class LiveIndex
{    internal LiveIndex(Snapshot snapshot,Lertaro.Core.IndexV2.Delta.DeltaOverlay restored):this(snapshot)
    {
        if(!ReferenceEquals(snapshot,restored.Snapshot))throw new InvalidDataException("restored_overlay_base");
        _delta=restored;
    }
    internal void SaveDeltaCheckpoint(string freshPath,byte[] baseHash,long cursor)
        =>Read((_,delta)=>{delta.SaveCheckpoint(freshPath,baseHash,cursor);return true;});
    // File IO runs without the live lock. A stale capture cannot erase later events.
    internal sealed class StagedCompaction : IDisposable
    {
        internal readonly LiveIndex Owner; internal readonly long Revision; internal Snapshot? Candidate;
        internal readonly string Path;
        internal StagedCompaction(LiveIndex owner,long revision,Snapshot candidate,string path) { Owner=owner;Revision=revision;Candidate=candidate;Path=path; }
        public void Dispose() { Candidate?.Dispose(); Candidate=null; }
    }
    internal StagedCompaction StageCompaction(string freshPath,CompactionStamp stamp)
    {
        if(File.Exists(freshPath)||Directory.Exists(freshPath)) throw new IOException("stage_requires_fresh_destination");
        var capture=Read((snapshot,delta)=>(Store:Compaction.BuildMergedStore(snapshot,delta,stamp,compactMftRows:true),Revision:_revision));
        try { SnapshotWriter.WriteProductBuild(capture.Store,freshPath); }
        finally { capture.Store.ReleaseScanRows(); }
        return new StagedCompaction(this,capture.Revision,Snapshot.Open(freshPath),freshPath);
    }
    internal bool TryCommitCompaction(StagedCompaction staged,Action<string> publish)
    {
        if(!ReferenceEquals(staged.Owner,this)) throw new InvalidOperationException("stage_owner");
        _lock.EnterWriteLock();
        try
        {
            EnsureUsable(); if(staged.Candidate==null) throw new ObjectDisposedException(nameof(StagedCompaction));
            if(_revision!=staged.Revision) return false;
            // Publish must use the product capability and atomic commit. Failure retains old live state.
            // This short commit section blocks queries; no full-index write/hash occurs here.
            var next=staged.Candidate;
            var overlay=new DeltaOverlay(next);
            publish(staged.Path);
            var old=_snapshot;
            _snapshot=next;
            _delta=overlay;
            Interlocked.Increment(ref _revision);
            staged.Candidate=null;
            old?.Dispose();
            return true;
        }
        finally { _lock.ExitWriteLock(); }
    }
}
