using System.Buffers;
using System.Numerics;

namespace Lertaro.Core.IndexV2.Persistence;

// Preserve first appearance order, using scanner name spans as keys. The table needs
// one 32-bit ID per bucket, and keeps no second copy of the names themselves.
internal sealed class NativeSnapshotNames
{
    readonly uint[] tokens;
    int count;

    NativeSnapshotNames(int maximum) => tokens = new uint[maximum];
    internal int Count => count;
    internal uint this[int index] => tokens[index];

    internal static NativeSnapshotNames Collect(NativeMftRows rows, List<int> order, uint[] nameIds)
    {
        var names = new NativeSnapshotNames(order.Count);
        var capacity = BitOperations.RoundUpToPowerOf2(checked((uint)(order.Count + order.Count / 2 + 1)));
        var buckets = new int[checked((int)capacity)];
        var mask = buckets.Length - 1;
        for (var row = 0; row < order.Count; row++)
        {
            var token = rows.NameTokenAt(order[row]);
            var slot = rows.HashName(token) & mask;
            while (buckets[slot] != 0)
            {
                var other = names.tokens[buckets[slot] - 1];
                if (rows.SameName(other, token)) break;
                slot = (slot + 1) & mask;
            }
            if (buckets[slot] == 0)
            {
                names.tokens[names.count++] = token;
                buckets[slot] = names.count;
            }
            nameIds[row] = (uint)(buckets[slot] - 1);
        }
        return names;
    }
}

// A contiguous MemoryStream grows by copying and holding a second large buffer.
// The on-disk section stays contiguous while the writer holds small fixed chunks.
internal sealed class SnapshotNameBuffer
{
    const int ChunkSize = 64 * 1024;
    readonly List<byte[]> chunks = new();
    internal int Length { get; private set; }

    internal void AppendName(ReadOnlySpan<char> name)
    {
        var length = SnapshotFormat.NameEncoding.GetByteCount(name);
        if (length <= 1024)
        {
            Span<byte> bytes = stackalloc byte[length];
            SnapshotFormat.NameEncoding.GetBytes(name, bytes);
            Append(bytes);
            return;
        }
        var rented = ArrayPool<byte>.Shared.Rent(length);
        try
        {
            var bytes = rented.AsSpan(0, length);
            SnapshotFormat.NameEncoding.GetBytes(name, bytes);
            Append(bytes);
        }
        finally { ArrayPool<byte>.Shared.Return(rented); }
    }

    internal void Append(ReadOnlySpan<byte> bytes)
    {
        while (!bytes.IsEmpty)
        {
            var offset = Length % ChunkSize;
            if (offset == 0) chunks.Add(new byte[ChunkSize]);
            var count = Math.Min(bytes.Length, ChunkSize - offset);
            bytes[..count].CopyTo(chunks[^1].AsSpan(offset));
            Length = checked(Length + count);
            bytes = bytes[count..];
        }
    }

    internal void WriteSection(FileStream stream, long[] offsets, SnapshotSection section)
    {
        stream.Position = offsets[(int)section];
        var left = Length;
        foreach (var chunk in chunks)
        {
            var count = Math.Min(left, ChunkSize);
            stream.Write(chunk.AsSpan(0, count));
            left -= count;
        }
    }
}
