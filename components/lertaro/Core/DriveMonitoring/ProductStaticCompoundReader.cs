using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
namespace Lertaro.Core.DriveMonitoring;
internal static partial class ProductCommitResolver {
    // This is an immutable, ordinary-reader view, not permission to resume a USN observer.
    // Pin and hash just the selected head and its immutable writer audit; release the mutable head
    // before opening the large baseline, so a newer writer can advance while this reader lives.
    internal static ProductCompoundReader OpenStaticCompound(string selectedV1,string head,CancellationToken cancel) {
        selectedV1=ProductNamespace.LocalPath(selectedV1);head=ProductNamespace.LocalPath(head);
        string baseDir=Path.GetDirectoryName(selectedV1)!,outDir=Path.GetDirectoryName(head)!;
        static bool Same(string a,string b)=>StringComparer.OrdinalIgnoreCase.Equals(a,b);
        if(!Same(Path.GetFileName(head),"current.compound.source.json"))throw new InvalidDataException("compound_head_name");
        using var a=new ProductCommitNamespace.Parents(baseDir);using var b=new ProductCommitNamespace.Parents(outDir);
        ProductOutputPrivacy.RequireAcl(baseDir);ProductOutputPrivacy.RequireAcl(outDir);
        CompoundSourceRecord chosen;string sha;
        var dataPins = new List<FileStream>();
        try {
        using(var seed=ProductCommitNamespace.PinFile(selectedV1))using(var current=ProductCommitNamespace.PinFile(head)){
            ValidateStaticLeaf(seed);ValidateStaticLeaf(current);
            var baseline=ProductSourceRecord.LoadVerifiedStream(seed);
            if(!Same(baseline.SnapshotPath,Path.Combine(baseDir,baseline.Generation+".idx"))||
               (!Same(selectedV1,Path.Combine(baseDir,"current.source.json"))&&!Same(selectedV1,baseline.SnapshotPath+".source.json")))throw new InvalidDataException("compound_seed_scope");
            if(baseline.Root.Length!=3||!Same(baseline.Root,Path.GetPathRoot(baseline.Root)!))throw new InvalidDataException("whole_volume_source_required");
            chosen=CompoundSourceRecord.Load(current);
            if(chosen.DeltaPath==null||!Same(chosen.DeltaPath,Path.Combine(outDir,chosen.Generation+".delta")))throw new InvalidDataException("compound_seed_binding");
            bool compacted=chosen.Baseline!=baseline;
            if(compacted)RequireCompactedBase(baseline,chosen.Baseline,outDir);
            current.Position=0;byte[] bytes=new byte[checked((int)current.Length)];current.ReadExactly(bytes);sha=Convert.ToHexString(SHA256.HashData(bytes));
            using var audit=ProductCommitNamespace.PinFile(chosen.DeltaPath+".source.json");ValidateStaticLeaf(audit);
            if(audit.Length!=bytes.Length||!CryptographicOperations.FixedTimeEquals(SHA256.HashData(audit),SHA256.HashData(bytes)))throw new InvalidDataException("compound_audit_mismatch");
            var basePin=ProductCommitNamespace.PinFile(chosen.Baseline.SnapshotPath);dataPins.Add(basePin);
            ValidateStaticLeaf(basePin);
            if(compacted) {
                var ledger=ProductSnapshotWriteScope.Load(outDir);
                var identity=ProductNamespace.Identity(basePin.SafeFileHandle,false);
                if(!ledger.Entries.Contains(new ProductSnapshotWriteScope.Entry(chosen.Baseline.Generation,identity)))
                    throw new InvalidDataException("compound_base_identity");
            }
            var deltaPin=ProductCommitNamespace.PinFile(chosen.DeltaPath);dataPins.Add(deltaPin);
            ValidateStaticLeaf(deltaPin);
            if(deltaPin.Length<40||deltaPin.Length>ProductDeltaOutput.MaximumBytes)throw new InvalidDataException("delta_output_length");
        }
        return SelectCompatible(chosen,false,cancel,true,head,sha);
        } finally {foreach(var pin in dataPins)pin.Dispose();}
    }

    static void RequireCompactedBase(ProductSourceRecord seed,ProductSourceRecord next,string output)
    {
        if(next.SourceId!=seed.SourceId||next.Root!=seed.Root||next.Guid!=seed.Guid||next.Serial!=seed.Serial||
            next.RootId!=seed.RootId||next.Journal!=seed.Journal||next.Cursor<seed.Cursor||
            next.Generation==seed.Generation||!Guid.TryParseExact(next.Generation,"N",out var generation)||
            next.Generation!=generation.ToString("N")||
            !StringComparer.OrdinalIgnoreCase.Equals(next.SnapshotPath,Path.Combine(output,next.Generation+".idx")))
            throw new InvalidDataException("compound_seed_binding");
    }
    static void ValidateStaticLeaf(FileStream file){
        if(!Win32Api.GetFileInformationByHandle(file.SafeFileHandle,out var info)||info.nNumberOfLinks!=1)throw new InvalidDataException("compound_leaf_identity");
        var acl=file.GetAccessControl();var raw=new RawSecurityDescriptor(acl.GetSecurityDescriptorBinaryForm(),0);
        if((raw.ControlFlags&ControlFlags.DiscretionaryAclPresent)==0||raw.DiscretionaryAcl==null)throw new InvalidDataException("output_dacl_absent");
        foreach(GenericAce ace in raw.DiscretionaryAcl)if(ace is not CommonAce c||c.IsCallback||(c.AceQualifier==AceQualifier.AccessAllowed&&((uint)c.AccessMask&0xf0000000u)!=0))throw new InvalidDataException("output_acl_unproven");
        using var user=WindowsIdentity.GetCurrent();var owner=acl.GetOwner(typeof(SecurityIdentifier))?.Value??throw new InvalidDataException("output_owner_mismatch");
        ProductOutputPrivacy.ValidateGrants(owner,user.User?.Value??throw new InvalidDataException("output_user_unavailable"),acl.GetAccessRules(true,true,typeof(SecurityIdentifier)).OfType<FileSystemAccessRule>().Select(r=>new ProductOutputPrivacy.Grant(r.IdentityReference.Value,r.AccessControlType==AccessControlType.Allow,r.FileSystemRights)));
    }
}
