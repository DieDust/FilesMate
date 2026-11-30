using System.Security.Cryptography;
using System.Text;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.IndexV2.Delta;

public sealed partial class DeltaOverlay
{
    // The cursor must describe the overlay held under the live query and journal batch locks.
    internal const int CheckpointLimit = 32 * 1024 * 1024;
    internal const int CompactionThreshold = 24 * 1024 * 1024;

    internal byte[] EncodeCheckpoint(byte[] baseSha256, long nextUsn)
        => TryEncodeCheckpoint(baseSha256, nextUsn, CheckpointLimit)
            ?? throw new InvalidDataException("Delta checkpoint exceeds prototype limit");

    internal byte[]? TryEncodeCheckpoint(byte[] baseSha256, long nextUsn, int limit = CompactionThreshold)
    {
        try { return EncodeBounded(baseSha256, nextUsn, limit); }
        catch (CheckpointTooLargeException) { return null; }
    }

    private byte[] EncodeBounded(byte[] baseSha256, long nextUsn, int limit)
    {
        if (baseSha256.Length != 32 || nextUsn < Snapshot.NextUsn) throw new ArgumentException("Invalid base or cursor");
        using var data = new MemoryStream();
        using (var w = new BinaryWriter(new CheckpointStream(data, limit), Encoding.UTF8))
        {
            w.Write(baseSha256); w.Write(Snapshot.SourceKey); w.Write(Snapshot.JournalId); w.Write(nextUsn);
            w.Write(FileCountDelta); w.Write(DirCountDelta);
            w.Write(DeletedBase.Count); foreach (int row in DeletedBase.Order()) w.Write(row);
            w.Write(BaseOverrides.Count); foreach (var pair in BaseOverrides.OrderBy(p => p.Key)) { w.Write(pair.Key); WriteRecord(w, pair.Value); }
            w.Write(Added.Count); foreach (var record in Added) WriteRecord(w, record);
            w.Write(RenamedAway.Count); foreach (var pair in RenamedAway.OrderBy(p => p.Key)) { w.Write(pair.Key); WriteId(w, pair.Value); }
            w.Write(MetadataOverrides.Count); foreach (var pair in MetadataOverrides.OrderBy(p => p.Key))
            { w.Write(pair.Key); w.Write(pair.Value.Size); w.Write(pair.Value.Creation); w.Write(pair.Value.LastWrite); w.Write(pair.Value.LastAccess); }
            // Preserve this map exactly: hard-link Added rows intentionally aren't in it.
            w.Write(_addedById.Count); foreach (var pair in _addedById.OrderBy(p => p.Key)) { WriteId(w, pair.Key); w.Write(pair.Value); }
        }
        var body = data.GetBuffer().AsSpan(0, (int)data.Length);
        var framed = new byte[40 + body.Length];
        using var writer = new BinaryWriter(new MemoryStream(framed));
        writer.Write(0x31444D46); writer.Write(body.Length); writer.Write(SHA256.HashData(body)); writer.Write(body);
        writer.Flush(); return framed;
    }

    private sealed class CheckpointTooLargeException : Exception { }

    private sealed class CheckpointStream(MemoryStream data, int limit) : Stream
    {
        public override bool CanRead => false;
        public override bool CanSeek => false;
        public override bool CanWrite => true;
        public override long Length => data.Length;
        public override long Position
        {
            get => data.Position;
            set => throw new NotSupportedException();
        }
        public override void Flush() => data.Flush();
        public override int Read(byte[] buffer, int offset, int count) => throw new NotSupportedException();
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();

        private void RequireCapacity(int bytes)
        {
            if (Position + bytes > limit) throw new CheckpointTooLargeException();
        }

        public override void Write(byte[] buffer, int offset, int count)
        {
            RequireCapacity(count);
            data.Write(buffer, offset, count);
        }

        public override void Write(ReadOnlySpan<byte> buffer)
        {
            RequireCapacity(buffer.Length);
            data.Write(buffer);
        }

        public override void WriteByte(byte value)
        {
            RequireCapacity(1);
            data.WriteByte(value);
        }
    }
    internal void SaveCheckpoint(string freshPath, byte[] baseSha256, long nextUsn)
    {
        byte[] bytes=EncodeCheckpoint(baseSha256,nextUsn);
        using var file=new FileStream(freshPath,FileMode.CreateNew,FileAccess.Write,FileShare.None);
        file.Write(bytes); file.Flush(true);
    }
    internal static (DeltaOverlay Overlay, long NextUsn) LoadCheckpoint(Snapshot snapshot, string path, byte[] baseSha256)
    {
        using var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        using var outer = new BinaryReader(file, Encoding.UTF8, true);
        if (file.Length < 40 || file.Length > CheckpointLimit + 40 || outer.ReadInt32() != 0x31444D46) throw new InvalidDataException("Invalid delta header");
        int length = outer.ReadInt32();
        if (length < 0 || length != file.Length - 40) throw new InvalidDataException("Invalid delta length");
        byte[] digest = outer.ReadBytes(32), body = outer.ReadBytes(length);
        if (!CryptographicOperations.FixedTimeEquals(digest, SHA256.HashData(body))) throw new InvalidDataException("Invalid delta checksum");
        using var data = new MemoryStream(body, false); using var r = new BinaryReader(data, Encoding.UTF8);
        if (baseSha256.Length != 32 || !CryptographicOperations.FixedTimeEquals(r.ReadBytes(32), baseSha256) || r.ReadString() != snapshot.SourceKey || r.ReadUInt64() != snapshot.JournalId)
            throw new InvalidDataException("Delta belongs to a different base");
        long cursor = r.ReadInt64(); if (cursor < snapshot.NextUsn) throw new InvalidDataException("Delta cursor moved backwards");
        var d = new DeltaOverlay(snapshot) { FileCountDelta = r.ReadInt32(), DirCountDelta = r.ReadInt32() };
        int Count() { int n = r.ReadInt32(); if (n < 0 || n > (data.Length - data.Position) / 4) throw new InvalidDataException("Invalid delta collection count"); return n; }
        int Row() { int n = r.ReadInt32(); if (n < 0 || n >= snapshot.Count) throw new InvalidDataException("Invalid base row"); return n; }
        int count = Count(); for (int i=0; i<count; i++) if (!d.DeletedBase.Add(Row())) throw new InvalidDataException("Duplicate row");
        count = Count(); for (int i=0; i<count; i++) d.BaseOverrides.Add(Row(), ReadRecord(r, snapshot.Count));
        count = Count(); for (int i=0; i<count; i++) d.AppendAdded(ReadRecord(r, snapshot.Count));
        count = Count(); for (int i=0; i<count; i++) d.RenamedAway.Add(Row(), ReadId(r));
        count = Count(); for (int i=0; i<count; i++) d.MetadataOverrides.Add(Row(), (r.ReadInt64(), r.ReadUInt32(), r.ReadUInt32(), r.ReadUInt32()));
        count = Count(); for (int i=0; i<count; i++) { var id=ReadId(r); int n=r.ReadInt32(); if (n<0 || n>=d.Added.Count || d.Added[n].Id!=id) throw new InvalidDataException("Invalid added map"); d._addedById.Add(id,n); }
        if (data.Position != data.Length) throw new InvalidDataException("Trailing delta bytes");
        return (d, cursor);
    }
    private static void WriteId(BinaryWriter w, UInt128 id) { w.Write((ulong)id); w.Write((ulong)(id >> 64)); }
    private static UInt128 ReadId(BinaryReader r) { ulong low=r.ReadUInt64(); return ((UInt128)r.ReadUInt64()<<64)|low; }
    private static void WriteRecord(BinaryWriter w, DeltaRecord x)
    {
        WriteId(w,x.Id); w.Write(x.Name); w.Write(x.Flags); w.Write(x.Size); w.Write(x.Creation); w.Write(x.LastWrite); w.Write(x.LastAccess);
        w.Write(x.ParentBaseRow); WriteId(w,x.ParentFrn); w.Write(x.Removed);
        w.Write(x.Aliases?.Length ?? -1); if(x.Aliases!=null) foreach(var a in x.Aliases) w.Write(a);
        w.Write(x.ProviderIds.Length); w.Write(x.ProviderIds);
    }
    private static DeltaRecord ReadRecord(BinaryReader r, int baseCount)
    {
        var x = new DeltaRecord { Id=ReadId(r), Name=r.ReadString(), Flags=r.ReadUInt16(), Size=r.ReadInt64(), Creation=r.ReadUInt32(), LastWrite=r.ReadUInt32(), LastAccess=r.ReadUInt32(), ParentBaseRow=r.ReadInt32(), ParentFrn=ReadId(r), Removed=r.ReadBoolean() };
        if(x.ParentBaseRow < -1 || x.ParentBaseRow>=baseCount) throw new InvalidDataException("Invalid parent row");
        int count=r.ReadInt32(); if(count < -1 || count > r.BaseStream.Length-r.BaseStream.Position) throw new InvalidDataException("Invalid alias count");
        if(count>=0) { x.Aliases=new string[count]; for(int i=0;i<count;i++) x.Aliases[i]=r.ReadString(); }
        int bytes=r.ReadInt32(); if(bytes<0 || bytes>r.BaseStream.Length-r.BaseStream.Position) throw new InvalidDataException("Invalid providers");
        x.ProviderIds=r.ReadBytes(bytes); return x;
    }
}
