using System.Runtime.InteropServices;
using System.Text;

namespace Lertaro.Core;

// Keep names without a string object per row. ASCII uses one byte per character;
// other names retain their exact UTF-16 code units, including malformed pairs.
internal sealed class NativeMftRows : IReadOnlyList<FileRecord>
{
    const int RowShift = 12;
    const int RowCount = 1 << RowShift;
    const int NameShift = 15;
    const int NameCount = 1 << NameShift;
    const uint UnicodeName = 1u << 31;
    const uint MissingName = uint.MaxValue;

    readonly List<Row[]> rows = new();
    readonly List<byte[]> asciiNames = new();
    readonly List<char[]> unicodeNames = new();
    readonly uint[] recentNames = new uint[1 << 16];
    int bytesUsed = NameCount;
    int charsUsed = NameCount;

    internal NativeMftRows() => Array.Fill(recentNames, MissingName);
    public int Count { get; private set; }

    [StructLayout(LayoutKind.Sequential, Pack = 2)]
    readonly record struct Row(ulong Id, ulong Parent, long Size, uint Name, uint Created, uint Written,
        uint Accessed, FileRecordFlags Flags)
    {
        internal Row(FileRecord row, uint name) : this(checked((ulong)row.Id), checked((ulong)row.ParentId),
            row.Size, name, row.CreationTimeUnixSeconds, row.LastWriteTimeUnixSeconds,
            row.LastAccessTimeUnixSeconds, row.Flags) { }

        internal FileRecord Expand(string name) => new(Id, Parent, name, Flags, Size, Created, Written, Accessed);
    }

    ref Row At(int index)
    {
        if ((uint)index >= (uint)Count) throw new ArgumentOutOfRangeException(nameof(index));
        return ref rows[index >> RowShift][index & (RowCount - 1)];
    }

    internal static bool IsAscii(uint token) => (token & UnicodeName) == 0;

    internal ReadOnlySpan<byte> AsciiName(uint token)
    {
        var chunk = asciiNames[(int)(token >> NameShift)];
        var start = (int)(token & (NameCount - 1));
        var length = chunk[start] | (chunk[start + 1] << 8);
        return chunk.AsSpan(start + 2, length);
    }

    internal ReadOnlySpan<char> UnicodeNameAt(uint token)
    {
        var chunk = unicodeNames[(int)((token & ~UnicodeName) >> NameShift)];
        var start = (int)(token & (NameCount - 1));
        return chunk.AsSpan(start + 1, chunk[start]);
    }

    internal int HashName(uint token)
    {
        if (!IsAscii(token)) return string.GetHashCode(UnicodeNameAt(token), StringComparison.Ordinal);
        var bytes = AsciiName(token);
        Span<char> text = bytes.Length <= 256 ? stackalloc char[bytes.Length] : new char[bytes.Length];
        Ascii.ToUtf16(bytes, text, out _);
        return string.GetHashCode(text, StringComparison.Ordinal);
    }

    internal bool SameName(uint a, uint b)
    {
        if (a == b) return true;
        if (IsAscii(a) != IsAscii(b)) return false;
        return IsAscii(a) ? AsciiName(a).SequenceEqual(AsciiName(b))
            : UnicodeNameAt(a).SequenceEqual(UnicodeNameAt(b));
    }

    private uint Intern(string name)
    {
        // Keep a bounded direct-mapped cache for commonly repeated names.
        var slot = StringComparer.Ordinal.GetHashCode(name) & (recentNames.Length - 1);
        var prior = recentNames[slot];
        if (prior != MissingName)
        {
            var equal = IsAscii(prior) ? Ascii.Equals(AsciiName(prior), name.AsSpan())
                : UnicodeNameAt(prior).SequenceEqual(name.AsSpan());
            if (equal) return prior;
        }
        if (name.Length >= NameCount - 1) throw new InvalidDataException("native_name_length");
        var token = Ascii.IsValid(name) ? AppendAscii(name) : AppendUnicode(name);
        recentNames[slot] = token;
        return token;
    }

    private uint AppendAscii(string name)
    {
        if (bytesUsed + 2 + name.Length > NameCount) AddNameChunk(asciiNames, ref bytesUsed);
        var token = ((uint)(asciiNames.Count - 1) << NameShift) | (uint)bytesUsed;
        var current = asciiNames[^1];
        current[bytesUsed++] = (byte)name.Length;
        current[bytesUsed++] = (byte)(name.Length >> 8);
        Ascii.FromUtf16(name, current.AsSpan(bytesUsed, name.Length), out _);
        bytesUsed += name.Length;
        return token;
    }

    private uint AppendUnicode(string name)
    {
        if (charsUsed + 1 + name.Length > NameCount) AddNameChunk(unicodeNames, ref charsUsed);
        var token = UnicodeName | ((uint)(unicodeNames.Count - 1) << NameShift) | (uint)charsUsed;
        var current = unicodeNames[^1];
        current[charsUsed++] = (char)name.Length;
        name.AsSpan().CopyTo(current.AsSpan(charsUsed));
        charsUsed += name.Length;
        return token;
    }

    private static void AddNameChunk<T>(List<T[]> chunks, ref int used)
    {
        if (chunks.Count >= (1 << (31 - NameShift)) - 1) throw new OutOfMemoryException("native_name_arena");
        chunks.Add(new T[NameCount]);
        used = 0;
    }

    public FileRecord this[int index]
    {
        get
        {
            var row = At(index);
            var name = IsAscii(row.Name) ? Encoding.ASCII.GetString(AsciiName(row.Name))
                : new string(UnicodeNameAt(row.Name));
            return row.Expand(name);
        }
        set => At(index) = new Row(value, Intern(value.Name));
    }

    internal UInt128 IdAt(int index) => At(index).Id;
    internal UInt128 ParentAt(int index) => At(index).Parent;
    internal uint NameTokenAt(int index) => At(index).Name;
    internal FileRecord MetadataAt(int index) => At(index).Expand(string.Empty);
    internal bool DeletedAt(int index) => (At(index).Flags & FileRecordFlags.Deleted) != 0;

    internal void Add(FileRecord row)
    {
        var compact = new Row(row, Intern(row.Name));
        if ((Count & (RowCount - 1)) == 0) rows.Add(new Row[RowCount]);
        rows[Count >> RowShift][Count & (RowCount - 1)] = compact;
        Count++;
    }

    internal void RemoveAll(Predicate<FileRecord> match)
    {
        var kept = 0;
        for (var i = 0; i < Count; i++)
        {
            if (match(this[i])) continue;
            if (kept != i) At(kept) = At(i);
            kept++;
        }
        var chunks = kept == 0 ? 0 : ((kept - 1) >> RowShift) + 1;
        if (chunks < rows.Count) rows.RemoveRange(chunks, rows.Count - chunks);
        Count = kept;
    }

    internal void ReleaseMetadata()
    {
        rows.Clear();
        Count = 0;
    }

    internal void Release()
    {
        ReleaseMetadata();
        asciiNames.Clear();
        unicodeNames.Clear();
        bytesUsed = NameCount;
        charsUsed = NameCount;
        Array.Fill(recentNames, MissingName);
    }

    public IEnumerator<FileRecord> GetEnumerator()
    {
        for (var i = 0; i < Count; i++) yield return this[i];
    }
    System.Collections.IEnumerator System.Collections.IEnumerable.GetEnumerator() => GetEnumerator();
}
