using System.Text;
using System.Text.Json;
namespace Lertaro.Core.DriveMonitoring;
// V1 remains strict and unchanged. V2 explicitly separates base and applied cursor.
internal sealed record CompoundSourceRecord(ProductSourceRecord Baseline,string Generation,string? DeltaPath,string? DeltaHash,long AppliedCursor,CompoundSourceRecord? Previous=null)
{
    internal static CompoundSourceRecord Load(Stream stream)
    {
        if(!stream.CanSeek||stream.Length>32768) throw new InvalidDataException("compound_record_size");
        using var doc=JsonDocument.Parse(stream,new JsonDocumentOptions{MaxDepth=16});return Parse(doc.RootElement,true);
    }
    static CompoundSourceRecord Parse(JsonElement root,bool allowPrevious)
    {
        if(root.GetProperty("schema").GetInt32()==1)
        { using var old=new MemoryStream(Encoding.UTF8.GetBytes(root.GetRawText()));var pair=ProductSourceRecord.LoadCommit(old);var b=pair.Current;var legacyPrevious=allowPrevious&&pair.Previous!=null?new CompoundSourceRecord(pair.Previous,pair.Previous.Generation,null,null,pair.Previous.Cursor):null;return new(b,b.Generation,null,null,b.Cursor,legacyPrevious); }
        bool hasPrevious=root.TryGetProperty("previous",out var prior);
        Keys(root,hasPrevious?new[]{"schema","baseline_v1","generation","delta","previous"}:new[]{"schema","baseline_v1","generation","delta"});
        if(root.GetProperty("schema").GetInt32()!=2) throw new InvalidDataException("compound_schema");
        using var baseline=new MemoryStream(Encoding.UTF8.GetBytes(root.GetProperty("baseline_v1").GetRawText()));
        var record=ProductSourceRecord.LoadVerifiedStream(baseline); string generation=Str(root,"generation");
        if(!Hex(generation,32)||generation==record.Generation) throw new InvalidDataException("compound_generation");
        var delta=root.GetProperty("delta");Keys(delta,"path","sha256","journal_id","applied_usn");
        string path=Str(delta,"path"),hash=Str(delta,"sha256");long cursor=delta.GetProperty("applied_usn").GetInt64();
        if(!Path.IsPathFullyQualified(path)||!Hex(hash,64)||delta.GetProperty("journal_id").GetUInt64()!=record.Journal||cursor<record.Cursor||StringComparer.OrdinalIgnoreCase.Equals(Path.GetFullPath(path),record.SnapshotPath)) throw new InvalidDataException("compound_delta");
        CompoundSourceRecord? previous=null;
        if(hasPrevious&&prior.ValueKind!=JsonValueKind.Null)
        {
            if(!allowPrevious)throw new InvalidDataException("compound_previous_depth");previous=Parse(prior,false);
            var b=previous.Baseline;
            if(b.SourceId!=record.SourceId||b.RootId!=record.RootId||b.Serial!=record.Serial||!StringComparer.OrdinalIgnoreCase.Equals(b.Root,record.Root)||!StringComparer.OrdinalIgnoreCase.Equals(b.Guid,record.Guid)||b.Journal!=record.Journal||previous.AppliedCursor>cursor||previous.Generation==generation) throw new InvalidDataException("compound_previous_lineage");
        }
        return new(record,generation,Path.GetFullPath(path),hash,cursor,previous);
    }
    internal byte[] Serialize()
    {
        var bytes=JsonSerializer.SerializeToUtf8Bytes(ToObject(this,true));
        using var check=new MemoryStream(bytes);_ = Load(check);return bytes;
    }
    static object BaseObject(ProductSourceRecord b)=>new {schema=1,source_id=b.SourceId,identity=new{root_path=b.Root,volume_guid=b.Guid,volume_serial=b.Serial,root_file_id=b.RootId},current=new{generation=b.Generation,snapshot_path=b.SnapshotPath,snapshot_sha256=b.Hash,journal_id=b.Journal,applied_usn=b.Cursor},previous=(object?)null};
    static object ToObject(CompoundSourceRecord r,bool allowPrevious)
    {
        if(r.DeltaPath==null)return BaseObject(r.Baseline);
        if(!allowPrevious&&r.Previous!=null)throw new InvalidDataException("compound_previous_depth");
        return new{schema=2,baseline_v1=BaseObject(r.Baseline),generation=r.Generation,delta=new{path=r.DeltaPath,sha256=r.DeltaHash,journal_id=r.Baseline.Journal,applied_usn=r.AppliedCursor},previous=r.Previous==null?null:ToObject(r.Previous,false)};
    }
    static string Str(JsonElement e,string k)=>e.GetProperty(k).GetString()??throw new InvalidDataException("compound_value");
    static bool Hex(string s,int n)=>s.Length==n&&s.All(Uri.IsHexDigit);
    static void Keys(JsonElement e,params string[] names)
    { if(e.ValueKind!=JsonValueKind.Object)throw new InvalidDataException("compound_object");var seen=new HashSet<string>();foreach(var p in e.EnumerateObject())if(!names.Contains(p.Name)||!seen.Add(p.Name))throw new InvalidDataException("compound_field");if(seen.Count!=names.Length)throw new InvalidDataException("compound_missing"); }
}

// Identity-based shared-base retention experiment, not a disk-deletion authority.
// Production caller supplies identities from pinned product handles, never paths from JSON.
internal sealed class CompoundRetentionGraph
{
    internal readonly record struct Leaf(ulong VolumeSerial,UInt128 FileId);
    internal sealed record Generation(Leaf Base,Leaf? Delta);
    readonly object gate=new(); Generation? current,previous; readonly Dictionary<Leaf,int> readers=new();
    internal void Commit(Generation generation) { lock(gate) {previous=current;current=generation;} }
    internal IDisposable Pin(Generation generation)
    { lock(gate) { foreach(var leaf in Leaves(generation)) readers[leaf]=readers.GetValueOrDefault(leaf)+1; return new Lease(this,generation); } }
    internal bool IsProtected(Leaf leaf)
    { lock(gate) return readers.ContainsKey(leaf)||(current!=null&&Leaves(current).Contains(leaf))||(previous!=null&&Leaves(previous).Contains(leaf)); }
    static IEnumerable<Leaf> Leaves(Generation g) { yield return g.Base;if(g.Delta is {} d && d!=g.Base)yield return d; }
    sealed class Lease(CompoundRetentionGraph owner,Generation generation):IDisposable
    {
        int released;
        public void Dispose() { if(Interlocked.Exchange(ref released,1)!=0)return;lock(owner.gate)foreach(var leaf in Leaves(generation)){int n=owner.readers[leaf];if(n==1)owner.readers.Remove(leaf);else owner.readers[leaf]=n-1;} }
    }
}

