using System.Security.Cryptography;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Delta;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.DriveMonitoring;

internal sealed class ProductCompoundReader : IDisposable,ICommittedOwnerLifetime
{
    internal CompoundSourceRecord Record { get; }
    internal LiveIndex Live { get; }
    internal bool FellBack { get; }
    readonly List<IDisposable> pins;readonly object lifetime=new(); bool disposed,transferred,ownerClosed,unknown;
    internal string AuthorityPath {get;} internal string AuthoritySha256 {get;}
    internal ProductCompoundReader(CompoundSourceRecord record,LiveIndex live,bool fellBack,List<IDisposable> pins,string authorityPath,string authoritySha256)
    {Record=record;Live=live;FellBack=fellBack;this.pins=pins;AuthorityPath=authorityPath;AuthoritySha256=authoritySha256;}
    internal LiveIndex TakeLive(){lock(lifetime){if(disposed||transferred)throw new InvalidOperationException("compound_reader_transfer");transferred=true;return Live;}}
    public void ConfirmOwnerClosed(){lock(lifetime){if(unknown)throw new InvalidOperationException("compound_reader_close_unknown");if(transferred)ownerClosed=true;}}
    public void RetainUnknown(){lock(lifetime){if(unknown)return;unknown=true;ProductRetirementSafety.RetainUnknown(Path.GetDirectoryName(AuthorityPath)!,this);}}
    public void Dispose() {lock(lifetime){if(disposed||unknown)return;if(transferred&&!ownerClosed){RetainUnknown();throw new InvalidOperationException("compound_reader_close_unconfirmed");}try{if(!transferred)Live.Dispose();for(int i=pins.Count-1;i>=0;i--)pins[i].Dispose();disposed=true;}catch{RetainUnknown();throw;}}}
}
internal static partial class ProductCommitResolver
{
    // Read-only actual core entry. Does not authorize a volume scan, create a journal or allocate output.
    internal static ProductCompoundReader OpenCompatible(string authorityPath,ProductAuthorizedSource expected,ulong journalId,long firstRetainedUsn,long journalNextUsn,bool allowPrevious,CancellationToken cancel,bool requireLegacy=false)
        =>OpenCompatibleCore(authorityPath,expected,journalId,firstRetainedUsn,journalNextUsn,allowPrevious,cancel,true,requireLegacy);
    internal static ProductCompoundReader OpenCompatibleFixture(string authorityPath,ProductAuthorizedSource expected,ulong journalId,long firstRetainedUsn,long journalNextUsn,bool allowPrevious,CancellationToken cancel,bool requireLegacy=false)
        =>OpenCompatibleCore(authorityPath,expected,journalId,firstRetainedUsn,journalNextUsn,allowPrevious,cancel,false,requireLegacy);
    static ProductCompoundReader OpenCompatibleCore(string authorityPath,ProductAuthorizedSource expected,ulong journalId,long firstRetainedUsn,long journalNextUsn,bool allowPrevious,CancellationToken cancel,bool fresh,bool requireLegacy)
    {
        string path=Path.GetFullPath(authorityPath),root=Path.GetDirectoryName(path)!;
        using var parents=new ProductCommitNamespace.Parents(root);using var authority=ProductCommitNamespace.PinFile(path);
        string authorityHash=Convert.ToHexString(SHA256.HashData(authority));authority.Position=0;var current=LoadBoundAuthority(authority,requireLegacy);ProductLiveSourceFactory.VerifyAuthorization(current.Baseline,expected);
        if(fresh)current.Baseline.CheckFresh();CheckRetention(current,journalId,firstRetainedUsn,journalNextUsn);
        try{return SelectCompatible(current,false,cancel,fresh,path,authorityHash);}
        catch(Exception e) when(allowPrevious&&current.Previous!=null&&e is IOException or InvalidDataException or UnauthorizedAccessException)
        {var previous=current.Previous!;ProductLiveSourceFactory.VerifyAuthorization(previous.Baseline,expected);CheckRetention(previous,journalId,firstRetainedUsn,journalNextUsn);return SelectCompatible(previous,true,cancel,fresh,path,authorityHash);}
    }
    internal static CompoundSourceRecord LoadBoundAuthority(Stream authority,bool requireLegacy)
    {if(!requireLegacy)return ProductSourceRecord.LoadCompatible(authority);var b=ProductSourceRecord.LoadVerifiedStream(authority);return new(b,b.Generation,null,null,b.Cursor);}
    static void CheckRetention(CompoundSourceRecord r, ulong id, long first, long next)
    {
        string? failure = new UsnJournalInfo(id, first, next).ResumeFailure(r.Baseline.Journal, r.AppliedCursor);
        if (failure != null) throw new DeltaCheckpointPublication.JournalGapException(failure);
    }
    static ProductCompoundReader SelectCompatible(CompoundSourceRecord record,bool fallback,CancellationToken cancel,bool fresh,string authorityPath,string authorityHash)
    {
        var pins=new List<IDisposable>();Snapshot? snapshot=null;LiveIndex? live=null;
        try
        {
            var b=record.Baseline;pins.Add(new ProductCommitNamespace.Parents(Path.GetDirectoryName(b.SnapshotPath)!));
            var basePin=ProductCommitNamespace.PinFile(b.SnapshotPath);pins.Add(basePin);
            string actual=ProductLiveSourceFactory.HashCancellable(basePin,cancel);if(!actual.Equals(b.Hash,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("snapshot_hash");
            snapshot=Snapshot.Open(b.SnapshotPath);b.CheckSnapshotHeader(snapshot);if(!snapshot.IsComplete)throw new InvalidDataException("snapshot_incomplete");
            DeltaOverlay delta=new(snapshot);
            if(record.DeltaPath!=null)
            {
                pins.Add(new ProductCommitNamespace.Parents(Path.GetDirectoryName(record.DeltaPath)!));
                var deltaPin=ProductCommitNamespace.PinFile(record.DeltaPath);pins.Add(deltaPin);
                if(!ProductLiveSourceFactory.HashCancellable(deltaPin,cancel).Equals(record.DeltaHash,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("delta_hash");
                var restored=DeltaOverlay.LoadCheckpoint(snapshot,record.DeltaPath,Convert.FromHexString(actual));
                if(restored.NextUsn!=record.AppliedCursor)throw new InvalidDataException("delta_applied_cursor");delta=restored.Overlay;
            }
            cancel.ThrowIfCancellationRequested();if(fresh)b.CheckFresh();
            live=new LiveIndex(snapshot,delta);snapshot=null;var result=new ProductCompoundReader(record,live,fallback,pins,authorityPath,authorityHash);live=null;return result;
        }
        catch{live?.Dispose();snapshot?.Dispose();for(int i=pins.Count-1;i>=0;i--)pins[i].Dispose();throw;}
    }
}
