using System.Security.Cryptography;
using System.Text.Json;
namespace Lertaro.Core.DriveMonitoring;

// Opt-in delta writer. Keeps the old snapshot ownership/retirement protocol untouched.
// Provenance is not publication and grants NO deletion/retirement authority.
internal sealed class ProductDeltaOutput : IDisposable
{
    internal const int MaximumBytes = 32 * 1024 * 1024 + 40;
    internal sealed record Provenance(int Schema,string Kind,string SourceId,string Generation,ProductFileIdentity OutputIdentity,ProductFileIdentity FileIdentity,long Length,string Sha256);
    internal sealed class Receipt : IDisposable
    {
        internal string Path {get;} internal string Generation {get;} internal string Sha256 {get;}
        internal long Length {get;} internal ProductFileIdentity Identity {get;}
        readonly FileStream pin;
        internal Receipt(string path,Provenance proof,FileStream pin) {Path=path;Generation=proof.Generation;Sha256=proof.Sha256;Length=proof.Length;Identity=proof.FileIdentity;this.pin=pin;}
        public void Dispose()=>pin.Dispose();
    }
    readonly ProductOutputCapability capability;readonly ProductOutputBinding binding;readonly string sourceId;
    bool disposed;
    internal Action<string>? FaultPoint {get;set;} // Internal deterministic fault tests, not request data.
    ProductDeltaOutput(ProductOutputCapability capability,ProductOutputBinding binding,string sourceId) {this.capability=capability;this.binding=binding;this.sourceId=sourceId;}
    internal static ProductDeltaOutput Bind(ProductOutputBinding binding,Action<Action> ordinary,long limitBytes,long freeReserveBytes,string sourceId)
    {
        // Mandatory budget: unlike legacy snapshots, delta output cannot be bound without a cap.
        if(!Guid.TryParseExact(sourceId,"N",out _))throw new InvalidDataException("delta_source_id");
        return new(ProductOutputCapability.Bind(binding,ordinary,limitBytes,freeReserveBytes,sourceId,retained:true),binding,sourceId);
    }
    internal string Root=>binding.Path;
    internal ProductOutputCapability Capability=>capability;
    internal void Run(Action action) {ObjectDisposedException.ThrowIf(disposed,this);capability.Run(action);}
    internal Receipt Write(ReadOnlyMemory<byte> encodedCheckpoint)
    {
        ObjectDisposedException.ThrowIf(disposed,this);
        if(encodedCheckpoint.Length<40||encodedCheckpoint.Length>MaximumBytes)throw new InvalidDataException("delta_output_length");
        // Stable byte snapshot prevents a caller-owned array changing between digest and write.
        byte[] bytes=encodedCheckpoint.ToArray();string sha=Convert.ToHexString(SHA256.HashData(bytes));
        string generation=Guid.NewGuid().ToString("N"),path=System.IO.Path.Combine(binding.Path,generation+".delta");
        Receipt? result=null;
        capability.Run(()=>
        {
            RecoverableGenerationRetirement.RequireOrdinary();ProductOutputPrivacy.Require(binding.Path);
            var actual=ProductOutputCapability.CaptureOrdinary(binding.Path,binding.Nonce);
            if(actual!=binding)throw new InvalidDataException("delta_output_binding");
            using var storage = ProductIndexStorage.Reserve(binding.Path, bytes.LongLength);
            ProductSnapshotBudget.RequireRetainedCapacity(binding.Path,bytes.LongLength);FaultPoint?.Invoke("after_reserve");
            Provenance proof;
            using(var file=new FileStream(path,FileMode.CreateNew,FileAccess.Write,FileShare.Read))
            {
                var id=ProductNamespace.Identity(file.SafeFileHandle,false);
                var outputId=new ProductFileIdentity(binding.Serial64,0,binding.FileId);
                using(var outputPin=new ProductNamespace.Pins(binding.Path,true)) outputId=ProductNamespace.Identity(outputPin.Leaf,true);
                proof=new(1,"delta-inflight",sourceId,generation,outputId,id,bytes.LongLength,sha);
                string proofPath=path+".provenance.json";
                using(var witness=new FileStream(proofPath,FileMode.CreateNew,FileAccess.Write,FileShare.None)) {JsonSerializer.Serialize(witness,proof);witness.Flush(true);}
                using(var witness=ProductCommitNamespace.PinFile(proofPath))
                    if(JsonSerializer.Deserialize<Provenance>(witness)!=proof)throw new InvalidDataException("delta_provenance_readback");
                FaultPoint?.Invoke("after_provenance");file.Write(bytes);file.Flush(true);
                if(ProductNamespace.Identity(file.SafeFileHandle,false)!=id)throw new InvalidDataException("delta_identity_changed");
            }
            FaultPoint?.Invoke("after_flush");
            var pin=ProductCommitNamespace.PinFile(path);
            try
            {
                if(ProductNamespace.Identity(pin.SafeFileHandle,false)!=proof.FileIdentity||pin.Length!=proof.Length||Convert.ToHexString(SHA256.HashData(pin))!=sha)throw new InvalidDataException("delta_output_readback");
                pin.Position=0;result=new Receipt(path,proof,pin);pin=null!;
            }
            finally {pin?.Dispose();}
        });
        return result??throw new InvalidDataException("delta_output_not_executed");
    }
    public void Dispose(){if(disposed)return;disposed=true;capability.Dispose();}
}
