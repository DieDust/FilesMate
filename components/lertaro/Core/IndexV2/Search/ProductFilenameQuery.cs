using System.Text;
using Lertaro.Core.IndexV2.Persistence;
using Lertaro.Core.SearchIndex.Fzf;
namespace Lertaro.Core.IndexV2.Search;

// Product-owned, bounded filename language. It is not FZF/regex/path syntax.
public sealed class ProductFilenameQuery
{
    readonly string[] words;
    readonly string? suffix;
    readonly byte[] invariantAnchor, asciiAnchor;
    readonly byte[]? asciiSuffix;
    readonly byte[][]? asciiWords;
    static bool PlainAscii(string x)=>x.All(c=>c<=127);
    static bool Invariant(char c)=>(c>='0'&&c<='9')||(c>='\u4e00'&&c<='\u9fff')||c is '_' or '-' or '.';
    static byte[] Anchor(IEnumerable<string> strings,Func<char,bool> accepts) {
        string best="";
        foreach(var s in strings) for(int i=0;i<s.Length;) {
            int j=i;while(j<s.Length&&accepts(s[j]))j++;
            if(j-i>best.Length)best=s[i..j];i=j+1;
        }
        return Encoding.UTF8.GetBytes(best);
    }
    ProductFilenameQuery(List<string> words,string? ext) {
        this.words=words.OrderByDescending(s=>s.Length).ToArray();suffix=ext;
        var parts=ext==null?this.words:this.words.Append(ext);
        invariantAnchor=Anchor(parts,Invariant);asciiAnchor=Anchor(parts,c=>c<=127);
        if(this.words.All(PlainAscii) && (ext==null||PlainAscii(ext))){
            asciiWords=this.words.Select(Encoding.ASCII.GetBytes).ToArray();
            asciiSuffix=ext==null?null:Encoding.ASCII.GetBytes(ext);
        }
    }
    static bool AsciiContains(ReadOnlySpan<byte> name, ReadOnlySpan<byte> word) {
        if(word.IsEmpty)return true;byte a=word[0], b=(a>=(byte)'A'&&a<=(byte)'Z')?(byte)(a+32):(a>=(byte)'a'&&a<=(byte)'z')?(byte)(a-32):a;
        while(name.Length>=word.Length) {
            var n=name.IndexOfAny(a,b);if(n<0||name.Length-n<word.Length)return false;
            if(Ascii.EqualsIgnoreCase(name.Slice(n,word.Length),word))return true;
            name=name[(n+1)..];
        }
        return false;
    }
    bool SnapshotMatches(ReadOnlySpan<byte> bytes,bool ascii,ref char[] scratch) {
        if(bytes.IsEmpty||(!invariantAnchor.AsSpan().IsEmpty&&bytes.IndexOf(invariantAnchor)<0))return false;
        if(ascii&&asciiWords!=null) {
            if(asciiSuffix!=null && (bytes.Length<asciiSuffix.Length || !Ascii.EqualsIgnoreCase(bytes[^asciiSuffix.Length..],asciiSuffix)))return false;
            foreach(var word in asciiWords)if(!AsciiContains(bytes,word))return false;
            return true;
        }
        if(ascii&&asciiAnchor.Length>0&&!AsciiContains(bytes,asciiAnchor))return false;
        if(bytes.Length>scratch.Length){int n=Encoding.UTF8.GetCharCount(bytes);if(n>scratch.Length)scratch=new char[n];}
        int written=Encoding.UTF8.GetChars(bytes,scratch);return Matches(scratch.AsSpan(0,written));
    }

    static bool Separator(char c)=> c==' ' || c=='\t' || c=='\u3000';
    static bool Literal(char c)=>c>=32 && !char.IsControl(c) && !"|:*?\\/<>\"!^$`~()[]{}=".Contains(c);
    public static bool TryParse(string? text,out ProductFilenameQuery plan)
    {
        plan=null!; if(text==null || Encoding.UTF8.GetByteCount(text)>256)return false;
        var words=new List<string>();string? ext=null; int i=0;
        while(i<text.Length) {
            while(i<text.Length && Separator(text[i])) i++;
            if(i==text.Length) break;
            bool phrase=text[i]=='"'; int start=phrase?++i:i;
            while(i<text.Length && (phrase?text[i]!='"':!Separator(text[i]))) i++;
            string word=text[start..i];
            if(phrase && (i==text.Length || (++i<text.Length&&!Separator(text[i]))))return false;
            if(!phrase && word.StartsWith("ext:",StringComparison.OrdinalIgnoreCase)) {
                var value=word[4..]; if(ext!=null || value.Length is <1 or >16 || !value.All(char.IsAsciiLetterOrDigit))return false;
                ext="."+value;continue;
            }
            if(string.IsNullOrWhiteSpace(word)||words.Count==8||!word.All(Literal)||(!phrase && (word.Equals("OR",StringComparison.OrdinalIgnoreCase)||word.Equals("AND",StringComparison.OrdinalIgnoreCase)||word.Equals("NOT",StringComparison.OrdinalIgnoreCase)||word.StartsWith('-'))))return false;
            words.Add(word);
        }
        if(words.Count==0&&ext==null)return false;
        plan=new(words,ext);return true;
    }
    bool Matches(ReadOnlySpan<char> name) {
        if(name.IsEmpty || (suffix!=null && (name.Length<suffix.Length || !name.EndsWith(suffix,StringComparison.OrdinalIgnoreCase))))return false;
        foreach(var w in words)if(!name.Contains(w,StringComparison.OrdinalIgnoreCase))return false;
        return true;
    }
    // Typed scope: use snapshot's real directory identity; never infer scope from prettified path.
    public static bool ValidScopePath(string? path) {
        if(path==null || path.Length<3 || path.Length>32760 || !char.IsAsciiLetter(path[0]) || path[1]!=':' || path[2]!='\\')return false;
        if(path.Length==3)return true;
        foreach(var part in path[3..].Split('\\')) {
            if(part.Length==0 || part.EndsWith('.')||part.EndsWith(' ')||part.Any(c=>char.IsControl(c)||"/:*?\"<>|".Contains(c)))return false;
        }
        return true;
    }
    public bool SearchInDirectory(LiveIndex index,string path,uint volume,ulong objectId,int limit,Action<SearchResult> emit,CancellationToken token) {
        if(limit is <1 or >1000||!ValidScopePath(path)||objectId==0)return false;
        token.ThrowIfCancellationRequested();
        return index.Read((s,d)=> s.VolumeSerialNumber==volume && DirectoryEnumerator.Enumerate(s,d,path,true,null,limit,emit,token,
            (name,isDir)=> (!isDir||suffix==null) && Matches(name),objectId));
    }
    // Only the selected immutable snapshot and its overlay: no filesystem enumeration,
    // no ancestor/alias fallback, no pre-capped per-word intersection. Cap actual matches.
    public void Search(LiveIndex index,int limit,Action<SearchResult> emit,CancellationToken token)
    {
        if(limit is <1 or >1000)throw new ArgumentOutOfRangeException(nameof(limit));
        token.ThrowIfCancellationRequested();
        index.Read<object?>((s,d)=>{
            int count=0;var flags=s.Flags;var changed=!d.HasNoBaseChanges;
            const ushort deleted=(ushort)FileRecordFlags.Deleted, dir=(ushort)FileRecordFlags.Directory;
            bool Emit(int row,ushort f) {
                if((f&deleted)!=0 || (suffix!=null && (f&dir)!=0))return false;
                emit(ResultBuilder.ToResult(s,d,new FzfRank(row,0,0))); return ++count==limit;
            }
            // Match each indexed spelling only once. Reuse UTF-16 scratch rather than
            // allocating a new string for every name on millions-entry sources.
            char[] chars=new char[256];
            for(int uid=0;uid<s.UniqueCount;uid++) {
                if((uid&255)==0)token.ThrowIfCancellationRequested();
                if(!SnapshotMatches(s.UniqueNameUtf8(uid),s.IsUniqueAscii(uid),ref chars))continue;
                foreach(var row in s.RowsForUid(uid)) {token.ThrowIfCancellationRequested();if(!(changed&&d.IsSuperseded(row)) && Emit(row,flags[row]))return null;}
            }
            foreach(var (row,r) in d.BaseOverrides){token.ThrowIfCancellationRequested();if(!r.Removed && Matches(r.Name) && Emit(row,r.Flags))return null;}
            for(int i=0;i<d.Added.Count;i++){token.ThrowIfCancellationRequested();var r=d.Added[i];if(!r.Removed&&Matches(r.Name)&&Emit(s.Count+i,r.Flags))return null;}
            return null;
        });
    }
}
