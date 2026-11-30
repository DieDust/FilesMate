using System.Security.Cryptography;
using System.Text.Json;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.IndexV2.Delta;

// Isolated protocol experiment. The directory must be caller-owned, single-writer, local NTFS.
// NOT a replacement for product capability/ownership-ledger security or disk budget enforcement.
internal sealed class DeltaCheckpointPublication
{
    internal sealed record Reference(string Leaf, string Sha256, long Cursor);
    internal sealed record Head(int Schema, string BaseSha256, ulong JournalId, Reference Current, Reference? Previous);
    internal enum Boundary { DeltaFlushed, DeltaVerified, HeadFlushed, HeadReplaced }
    internal sealed class JournalGapException : IOException
    {
        internal string Reason { get; }
        internal JournalGapException(string reason = "journal_gap") : base("journal_gap_rebuild_required") => Reason = reason;
    }
    readonly string directory; readonly Snapshot snapshot; readonly byte[] baseHash;
    string HeadPath => Path.Combine(directory,"head.json");
    internal DeltaCheckpointPublication(string directory, Snapshot snapshot, byte[] baseHash)
    { this.directory=directory; this.snapshot=snapshot; this.baseHash=baseHash.ToArray(); }
    static string Hash(string p) { using var file=File.OpenRead(p); return Convert.ToHexString(SHA256.HashData(file)); }
    Head ReadHead()
    {
        using var f=File.OpenRead(HeadPath); if(f.Length>8192) throw new InvalidDataException("head_size");
        var head=JsonSerializer.Deserialize<Head>(f)??throw new InvalidDataException("head_empty");
        if(head.Schema!=1 || head.BaseSha256!=Convert.ToHexString(baseHash) || head.JournalId!=snapshot.JournalId || head.Current==null) throw new InvalidDataException("head_binding");
        return head;
    }
    internal void Commit(DeltaOverlay delta,long cursor,Action<Boundary>? stopAt=null)
    {
        // Production caller must hold the original writer lease AND capture gate across this operation.
        if(!ReferenceEquals(delta.Snapshot,snapshot)) throw new InvalidDataException("wrong_overlay_base");
        Head? old=File.Exists(HeadPath)?ReadHead():null;
        if(old!=null && cursor<old.Current.Cursor) throw new InvalidDataException("cursor_regressed");
        string leaf=Guid.NewGuid().ToString("N")+".delta", path=Path.Combine(directory,leaf);
        delta.SaveCheckpoint(path,baseHash,cursor); stopAt?.Invoke(Boundary.DeltaFlushed);
        var restored=DeltaOverlay.LoadCheckpoint(snapshot,path,baseHash); if(restored.NextUsn!=cursor) throw new InvalidDataException("readback_cursor");
        stopAt?.Invoke(Boundary.DeltaVerified);
        var next=new Head(1,Convert.ToHexString(baseHash),snapshot.JournalId,new(leaf,Hash(path),cursor),old?.Current);
        string staged=Path.Combine(directory,Guid.NewGuid()+".head.pending");
        using(var f=new FileStream(staged,FileMode.CreateNew,FileAccess.Write,FileShare.None)) { JsonSerializer.Serialize(f,next); f.Flush(true); }
        stopAt?.Invoke(Boundary.HeadFlushed);
        // Replacement is on the same NTFS volume. Old head retained for QA, never a guessed fallback.
        if(old==null) File.Move(staged,HeadPath); else File.Replace(staged,HeadPath,Path.Combine(directory,Guid.NewGuid()+".old-head"));
        stopAt?.Invoke(Boundary.HeadReplaced);
    }
    internal (DeltaOverlay Overlay,long Cursor,bool Fallback) Recover(ulong journalId,long firstRetainedUsn,long journalNextUsn)
    {
        var head=ReadHead();
        if(journalId!=head.JournalId) throw new JournalGapException();
        try { var live=ReadReference(head.Current); CheckCursor(live.NextUsn,firstRetainedUsn,journalNextUsn); return(live.Overlay,live.NextUsn,false); }
        catch(JournalGapException) { throw; }
        catch(Exception e) when (e is IOException or InvalidDataException or JsonException)
        {
            if(head.Previous==null) throw;
            var prior=ReadReference(head.Previous); CheckCursor(prior.NextUsn,firstRetainedUsn,journalNextUsn); return(prior.Overlay,prior.NextUsn,true);
        }
    }
    (DeltaOverlay Overlay,long NextUsn) ReadReference(Reference reference)
    {
        if(reference.Leaf==null || reference.Leaf.Length!=38 || !reference.Leaf.EndsWith(".delta",StringComparison.Ordinal) || !Guid.TryParseExact(reference.Leaf[..32],"N",out _)) throw new InvalidDataException("delta_leaf");
        string path=Path.Combine(directory,reference.Leaf); if(Hash(path)!=reference.Sha256) throw new InvalidDataException("delta_identity");
        var restored=DeltaOverlay.LoadCheckpoint(snapshot,path,baseHash); if(restored.NextUsn!=reference.Cursor) throw new InvalidDataException("delta_cursor"); return restored;
    }
    static void CheckCursor(long applied,long first,long next) { if(first<0 || next<first || applied<first || applied>next) throw new JournalGapException(); }
    // Each checkpoint contains the COMPLETE current overlay against the SAME base, never a chain.
    // Compaction is a separate staged base+empty-overlay publication; no base swap before commit.
    internal static bool NeedsCompaction(int pendingChanges,long checkpointBytes) => pendingChanges>=200_000 || checkpointBytes>=DeltaOverlay.CheckpointLimit;
}
