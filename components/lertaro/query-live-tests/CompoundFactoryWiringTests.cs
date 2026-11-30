using System.Security.Cryptography;
using System.Threading.Channels;
using Lertaro.Core.DriveMonitoring;
using Lertaro.Core.Indexer.Usn;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Delta;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.Tests;

// Added while disk reserve prevents compilation. Must run before enabling v2 launch.
[TestClass] public sealed class CompoundFactoryWiringTests
{
    [TestMethod] public void SameDirectoryNameAndObjectOnTwoLogicalVolumesNeverInterchange() {
        // Synthetic snapshots only; neither drive is opened or enumerated. Re-use folder id 77 on purpose.
        string tmp=Path.Combine(Path.GetTempPath(),"FilesMate-Scope21-Volumes-"+Guid.NewGuid().ToString("N"));Directory.CreateDirectory(tmp);
        LiveIndex Build(string drive,uint serial) { var st=new FileRecordStore{SourceKey=drive,SourceKind=FileRecordSourceKind.LocalMft,IdKind=FileRecordIdKind.MftFrn,RootId=5,VolumeSerialNumber=serial,IsComplete=true,FileSystemType="NTFS",JournalId=1,NextUsn=2};
         st.Records.Add(new(5,5,"",FileRecordFlags.Directory|FileRecordFlags.SourceRoot));st.Records.Add(new(77,5,"考研资料",FileRecordFlags.Directory));st.Records.Add(new(78,77,"历史-"+drive+".txt",FileRecordFlags.None));string path=Path.Combine(tmp,drive+".idx");SnapshotWriter.Write(st,path);return new LiveIndex(Snapshot.Open(path));}
        using var a=Build("W",111);using var b=Build("Z",222);Assert.IsTrue(Lertaro.Core.IndexV2.Search.ProductFilenameQuery.TryParse("历史",out var q));
        void Check(LiveIndex idx,string dir,uint vol,bool expected,string? hit) {var hits=new List<string>();bool ok=q.SearchInDirectory(idx,dir,vol,77,1,r=>hits.Add(r.Name),CancellationToken.None);Assert.AreEqual(expected,ok);CollectionAssert.AreEqual(hit==null?Array.Empty<string>():new[]{hit},hits.ToArray());}
        Check(a,@"W:\考研资料",111,true,"历史-W.txt");Check(b,@"Z:\考研资料",222,true,"历史-Z.txt");Check(a,@"Z:\考研资料",222,false,null);Check(b,@"W:\考研资料",111,false,null);Check(a,@"Z:\考研资料",111,false,null);Check(b,@"Z:\考研资料",111,false,null);
    }
    sealed class FakeVolume:ProductVolumeAccess
    {
        internal readonly Channel<byte[]> Feed=Channel.CreateBounded<byte[]>(2);internal int Scanned,Bound,Disposed; internal bool ReportBeforeFailure;
        internal Func<CancellationToken,Task<byte[]>>? ReadOverride;
        internal UsnJournalInfo Journal=new(7,0,200);
        internal override UsnJournalInfo Query()=>Journal;
        internal override void Verify(ProductFileIdentity root,uint serial){if(root.Serial32!=serial)throw new InvalidDataException("volume_serial_mismatch");}
        internal override UsnDriveIndexResult Scan(string drive,UInt128 root,UsnJournalInfo journal,Action<int,int> progress,CancellationToken cancel){Scanned++;if(ReportBeforeFailure)progress(17,3);throw new InvalidOperationException("unexpected_scan");}
        internal override void Bind(UsnMonitor monitor,ProductFileIdentity root,uint serial,Func<bool> valid){if(!valid())throw new InvalidDataException("source_identity_changed");Bound++;monitor.BindReadOnlyFixture(ReadOverride??(ct=>Feed.Reader.ReadAsync(ct).AsTask()));}
        public override void Dispose(){Disposed=1;}
    }
    sealed class Fixture:IDisposable
    {
        internal readonly ProductSourceLaunch Launch;internal readonly string Seed;internal readonly byte[] BaseHash;readonly IDisposable outputLease;
        internal Fixture()
        {
            const string volumeRoot=@"C:\";using var root=new ProductNamespace.Pins(volumeRoot,true);var identity=ProductNamespace.Identity(root.Leaf,true);string guid=ProductNamespace.VolumeGuid(volumeRoot);
            string dir=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"FilesMate-DeltaFactory-QA",Guid.NewGuid().ToString("N"));Directory.CreateDirectory(dir);
            string output=Path.Combine(dir,Guid.NewGuid().ToString("N")),nonce=Guid.NewGuid().ToString("N");outputLease=ProductPrivateOutput.Create(output,nonce);var binding=ProductOutputCapability.CaptureOrdinary(output,nonce);
            Seed=Path.Combine(dir,"seed.idx");var store=new FileRecordStore{SourceKey="C",SourceKind=FileRecordSourceKind.LocalMft,IdKind=FileRecordIdKind.MftFrn,FileSystemType="NTFS",VolumeSerialNumber=identity.Serial32,RootId=identity.Id,JournalId=7,NextUsn=100,IsComplete=true};store.Records.Add(new(identity.Id,identity.Id,"",FileRecordFlags.Directory|FileRecordFlags.SourceRoot));SnapshotWriter.Write(store,Seed);BaseHash=SHA256.HashData(File.ReadAllBytes(Seed));
            string source=Guid.NewGuid().ToString("N");var baseline=new ProductSourceRecord(source,Guid.NewGuid().ToString("N"),volumeRoot,guid,identity.Serial32,identity.Id,Seed,Convert.ToHexString(BaseHash),7,100);
            string delta=Path.Combine(dir,Guid.NewGuid().ToString("N")+".delta");using(var snapshot=Snapshot.Open(Seed)){var overlay=new DeltaOverlay(snapshot);overlay.Upsert(90,identity.Id,"restored-only.txt",FileRecordFlags.None,1,0,0,0);overlay.Upsert(91,identity.Id,"2025 中国历史笔记.pdf",FileRecordFlags.None,8,0,0,0);overlay.Upsert(92,identity.Id,"历史 2025 原文.txt",FileRecordFlags.None,7,0,0,0);overlay.Upsert(93,identity.Id,"历史 现代.docx",FileRecordFlags.None,9,0,0,0);overlay.Upsert(500,identity.Id,"考研资料",FileRecordFlags.Directory,0,0,0,0);overlay.Upsert(501,identity.Id,"考研资料-备份",FileRecordFlags.Directory,0,0,0,0);overlay.Upsert(502,500,"子目录",FileRecordFlags.Directory,0,0,0,0);overlay.Upsert(503,501,"scope needle sibling.txt",FileRecordFlags.None,2,0,0,0);overlay.Upsert(504,500,"scope needle parent.txt",FileRecordFlags.None,2,0,0,0);overlay.Upsert(505,502,"scope needle nested.txt",FileRecordFlags.None,2,0,0,0);overlay.SaveCheckpoint(delta,BaseHash,200);}
            var record=new CompoundSourceRecord(baseline,Path.GetFileNameWithoutExtension(delta),delta,Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(delta))),200,new(baseline,baseline.Generation,null,null,100));string path=Path.Combine(dir,"current.compound.source.json");File.WriteAllBytes(path,record.Serialize());
            Launch=new(path,false,binding,64*1024*1024,new(source,volumeRoot,guid,identity.Serial32,identity.Serial64,identity.Id,new string('a',64)),OwnedCommit:true,AllowVerifiedPrevious:true,SnapshotWriteBudgetBytes:1024*1024,VolumeFreeReserveBytes:0,CompoundCheckpointV2:true);
        }
        public void Dispose()=>outputLease.Dispose(); // synthetic artifacts retained
    }
    [TestMethod]
    public void LargeOverlayCompactsAndRepeatedSavesReclaimGenerations()
    {
        using var fixture = new Fixture();
        var launch = fixture.Launch;
        using var reader = ProductCommitResolver.OpenCompatibleFixture(launch.RecordPath!, launch.AuthorizedSource,
            7, 0, 400, false, CancellationToken.None);
        using var output = ProductDeltaOutput.Bind(launch.Output, action => action(), 256L * 1024 * 1024, 0, launch.AuthorizedSource.SourceId);
        using var writer = new ProductCompoundCheckpointWriter(output, reader.Record);
        var live = reader.Live;
        int existingFiles = live.GetCounts().Files;
        ReadOnlySingleSourceOwner.PublishedGeneration Save(long u)
        {
            ReadOnlySingleSourceOwner.PublishedGeneration? saved = null;
            output.Run(() =>
            {
                var stamp = new CompactionStamp(7, u);
                var cut = writer.Capture(live, stamp);
                saved = cut.Merge ? writer.Compact(live, stamp, action => action()) : cut.Publish!();
            });
            return saved!;
        }
        void AddLongNames(int first)
        {
            live.Mutate((_, delta) =>
            {
                string stem = new('x', 191);
                for (int n = first; n < first + 170_000; n++)
                    delta.Upsert((ulong)n, launch.AuthorizedSource.RootId, stem + n.ToString("D6") + ".txt",
                        FileRecordFlags.None, 1, 0, 0, 0);
            });
        }

        var first = Save(201);
        AddLongNames(10_000);
        Assert.IsTrue(writer.Capture(live, new(7, 202)).Merge);
        var merged = Save(202);
        Assert.AreNotEqual(first.SnapshotPath, merged.SnapshotPath);
        Assert.AreEqual(0, live.PendingChangeCount);
        Assert.AreEqual(170_000 + existingFiles, live.GetCounts().Files);
        Assert.IsTrue(new FileInfo(merged.CheckpointPath!).Length < 1024);
        writer.Maintain(CancellationToken.None);
        Assert.IsFalse(File.Exists(first.CheckpointPath));
        Assert.IsTrue(File.Exists(fixture.Seed));

        long smallCheckpointBytes = 0;
        for (int i = 0; i < 45; i++)
        {
            live.Mutate((_, delta) =>
                delta.Upsert((ulong)(500_000 + i), launch.AuthorizedSource.RootId, $"post-merge-{i}.txt",
                    FileRecordFlags.None, 1, 0, 0, 0));
            var checkpoint = Save(203 + i);
            writer.Maintain(CancellationToken.None);
            Assert.AreEqual(2, Directory.GetFiles(launch.Output.Path, "*.delta").Length);
            Assert.AreEqual(1, Directory.GetFiles(launch.Output.Path, "*.idx").Length);
            smallCheckpointBytes = new FileInfo(checkpoint.CheckpointPath!).Length;
        }
        Assert.IsTrue(smallCheckpointBytes < 16_384);
        Assert.IsNull(writer.Capture(live, new(7, 247)).Publish);

        using (var pin = ProductCommitNamespace.PinFile(merged.SnapshotPath))
        {
            AddLongNames(200_000);
            var second = Save(248);
            writer.Maintain(CancellationToken.None);
            Assert.IsTrue(File.Exists(merged.SnapshotPath));
            Assert.AreNotEqual(merged.SnapshotPath, second.SnapshotPath);
            Assert.AreEqual(0, live.PendingChangeCount);
            using var restored = ProductCommitResolver.OpenCompatibleFixture(second.SourceRecordPath!,
                launch.AuthorizedSource, 7, 247, 400, false, CancellationToken.None);
            Assert.AreEqual(248L, restored.Record.AppliedCursor);
            Assert.AreEqual(live.GetCounts(), restored.Live.GetCounts());
        }
        writer.Maintain(CancellationToken.None);
        Assert.IsFalse(File.Exists(merged.SnapshotPath));
        Assert.AreEqual(1, Directory.GetFiles(launch.Output.Path, "*.idx").Length);
        Assert.AreEqual(1, Directory.GetFiles(launch.Output.Path, "*.delta").Length);
    }

    [TestMethod]
    public void PeriodicSavesCoalesceChangesAndKeepRecoverableJournalProgress()
    {
        using var fixture = new Fixture();
        var launch = fixture.Launch;
        using var reader = ProductCommitResolver.OpenCompatibleFixture(launch.RecordPath!, launch.AuthorizedSource,
            7, 0, 400, false, CancellationToken.None);
        using var output = ProductDeltaOutput.Bind(launch.Output, action => action(), 1024 * 1024, 0, launch.AuthorizedSource.SourceId);
        using var writer = new ProductCompoundCheckpointWriter(output, reader.Record);
        var live = reader.Live;
        var first = writer.Capture(live, new(7, 201), new(Environment.TickCount64, 100)).Publish!();
        long afterSave = Environment.TickCount64;
        long afterInterval = afterSave + ProductCompoundCheckpointWriter.SaveIntervalMs;
        for (long cursor = 202; cursor <= 260; cursor++)
        {
            var cut = writer.Capture(live, new(7, cursor), new(afterInterval, 100));
            Assert.IsNull(cut.Publish);
            Assert.IsFalse(cut.Merge);
        }
        CollectionAssert.AreEqual(new[] { first.CheckpointPath! }, Directory.GetFiles(launch.Output.Path, "*.delta"));
        live.Mutate((_, delta) => delta.Upsert(600, launch.AuthorizedSource.RootId, "new change.txt", FileRecordFlags.None, 1, 0, 0, 0));
        Assert.IsNull(writer.Capture(live, new(7, 261), new(afterSave, 100)).Publish);
        var batched = writer.Capture(live, new(7, 261), new(afterInterval, 100)).Publish!();
        Assert.AreEqual(261L, batched.Cursor);
        var protectedFromTrim = writer.Capture(live, new(7, 340), new(Environment.TickCount64, 261)).Publish!();
        Assert.AreEqual(340L, protectedFromTrim.Cursor);
        Assert.AreEqual(first.SnapshotPath, protectedFromTrim.SnapshotPath);
        using var restored = ProductCommitResolver.OpenCompatibleFixture(protectedFromTrim.SourceRecordPath!,
            launch.AuthorizedSource, 7, 320, 400, false, CancellationToken.None);
        Assert.AreEqual(340L, restored.Record.AppliedCursor);
        Assert.AreEqual(live.GetCounts(), restored.Live.GetCounts());
    }

    [TestMethod]
    public void FailedPublicationLeavesAuthorityAndReportsItsStage()
    {
        using var fixture = new Fixture();
        var launch = fixture.Launch;
        using var reader = ProductCommitResolver.OpenCompatibleFixture(launch.RecordPath!, launch.AuthorizedSource,
            7, 0, 240, false, CancellationToken.None);
        using var output = ProductDeltaOutput.Bind(launch.Output, action => action(), 1024 * 1024, 0, launch.AuthorizedSource.SourceId);
        using var writer = new ProductCompoundCheckpointWriter(output, reader.Record);
        var saved = writer.Capture(reader.Live, new(7, 201)).Publish!();
        byte[] before = File.ReadAllBytes(saved.SourceRecordPath!);
        writer.FaultPoint = point => { if (point == "before_commit") throw new IOException("fixture write interrupted"); };
        var failure = Assert.ThrowsExactly<ProductCompoundCheckpointWriter.SaveException>(() =>
            writer.Capture(reader.Live, new(7, 202)).Publish!());
        Assert.AreEqual("checkpoint_publish", ReadOnlySingleSourceOwner.CheckpointFailureCode(failure));
        CollectionAssert.AreEqual(before, File.ReadAllBytes(saved.SourceRecordPath!));
        writer.Maintain(CancellationToken.None);
        Assert.AreEqual(1, Directory.GetFiles(launch.Output.Path, "*.delta").Length);
        Assert.AreEqual(2, Directory.GetFiles(launch.Output.Path, "*.delta*.json").Length);
        writer.FaultPoint = null;
        Assert.AreEqual(202L, writer.Capture(reader.Live, new(7, 202)).Publish!().Cursor);
    }

    [TestMethod]
    public void UpgradeReclaimsArchivedV1FilesAndKeepsSelectedSnapshots()
    {
        using var fixture = new Fixture();
        var launch = fixture.Launch;
        string parent = Path.GetDirectoryName(launch.Output.Path)!;
        string legacy = Path.Combine(parent, Guid.NewGuid().ToString("N"));
        string nonce = Guid.NewGuid().ToString("N");
        using var directory = ProductPrivateOutput.Create(legacy, nonce);
        using var output = ProductOutputCapability.Bind(ProductOutputCapability.CaptureOrdinary(legacy, nonce),
            action => action(), 8 * 1024 * 1024, 0, launch.AuthorizedSource.SourceId);
        using var fixtureHead = File.OpenRead(launch.RecordPath!);
        var seed = CompoundSourceRecord.Load(fixtureHead).Baseline;
        var publisher = new ProductSourcePublisher(seed, null, legacy, null);
        string[] paths = new string[3];
        output.Run(() =>
        {
            for (int i = 0; i < paths.Length; i++)
            {
                long cursor = 100 + i;
                var store = new FileRecordStore
                {
                    SourceKey = "C", SourceKind = FileRecordSourceKind.LocalMft, IdKind = FileRecordIdKind.MftFrn,
                    FileSystemType = "NTFS", VolumeSerialNumber = seed.Serial, RootId = seed.RootId,
                    JournalId = seed.Journal, NextUsn = cursor, IsComplete = true,
                };
                store.Records.Add(new(seed.RootId, seed.RootId, "", FileRecordFlags.Directory | FileRecordFlags.SourceRoot));
                paths[i] = output.Allocate();
                SnapshotWriter.WriteProductBuild(store, paths[i]);
                using var file = File.OpenRead(paths[i]);
                publisher.Publish(paths[i], seed.Journal, cursor, Convert.ToHexString(SHA256.HashData(file)));
            }
        });
        Assert.AreEqual("quarantined", ProductRetirementScheduler.Run(legacy, CancellationToken.None).State);
        string archive = Path.Combine(legacy, "retired-" + Path.GetFileName(paths[0]));
        Assert.IsTrue(File.Exists(archive));
        var history = new ProductIndexHistory(launch.Output.Path, null, launch.AuthorizedSource);
        Assert.AreEqual(1, history.Reclaim(CancellationToken.None));
        Assert.IsFalse(File.Exists(archive));
        Assert.IsTrue(File.Exists(paths[1]));
        Assert.IsTrue(File.Exists(paths[2]));
        Assert.IsTrue(File.Exists(fixture.Seed));
    }

    [TestMethod]
    public void UpgradeReclaimsRecordedInterruptedSnapshotWithoutAnAuthority()
    {
        using var fixture = new Fixture();
        var launch = fixture.Launch;
        using var output = ProductOutputCapability.Bind(launch.Output, action => action(),
            launch.SnapshotWriteBudgetBytes, launch.VolumeFreeReserveBytes, launch.AuthorizedSource.SourceId);
        var path = output.Allocate();
        var unrelated = output.Allocate() + ".tmp";
        File.WriteAllText(unrelated, "unowned file");
        using var fixtureHead = File.OpenRead(launch.RecordPath!);
        var basis = CompoundSourceRecord.Load(fixtureHead).Baseline;
        var store = new FileRecordStore
        {
            SourceKey = "C", SourceKind = FileRecordSourceKind.LocalMft, IdKind = FileRecordIdKind.MftFrn,
            FileSystemType = "NTFS", VolumeSerialNumber = basis.Serial, RootId = basis.RootId,
            JournalId = basis.Journal, NextUsn = basis.Cursor, IsComplete = true,
        };
        store.Records.Add(new(basis.RootId, basis.RootId, "", FileRecordFlags.Directory | FileRecordFlags.SourceRoot));
        ProductSnapshotWriteScope.TestFault = point => { if (point == "before_move") throw new IOException("interrupted"); };
        try { Assert.ThrowsExactly<IOException>(() => output.Run(() => SnapshotWriter.WriteProductBuild(store, path))); }
        finally { ProductSnapshotWriteScope.TestFault = null; }
        Assert.IsTrue(new FileInfo(path + ".tmp").Length > 0);
        Assert.IsFalse(File.Exists(path));
        var history = new ProductIndexHistory(launch.Output.Path, null, launch.AuthorizedSource);
        Assert.AreEqual(1, history.Reclaim(CancellationToken.None));
        Assert.IsFalse(File.Exists(path + ".tmp"));
        Assert.IsTrue(File.Exists(unrelated));
        Assert.AreEqual(0, ProductSnapshotWriteScope.Load(launch.Output.Path).Entries.Length);
    }

    [TestMethod]
    public void UpgradeReclaimsAnAbandonedDeltaBeforeItsFirstPublication()
    {
        using var fixture = new Fixture();
        var launch = fixture.Launch;
        string legacy = Path.Combine(Path.GetDirectoryName(launch.Output.Path)!, Guid.NewGuid().ToString("N"));
        string nonce = Guid.NewGuid().ToString("N");
        using var directory = ProductPrivateOutput.Create(legacy, nonce);
        using var head = File.OpenRead(launch.RecordPath!);
        var source = CompoundSourceRecord.Load(head);
        string delta;
        using (var output = ProductDeltaOutput.Bind(ProductOutputCapability.CaptureOrdinary(legacy, nonce),
            action => action(), 1024 * 1024, 0, launch.AuthorizedSource.SourceId))
        using (var receipt = output.Write(File.ReadAllBytes(source.DeltaPath!)))
            delta = receipt.Path;

        string unrelated = Path.Combine(legacy, Guid.NewGuid().ToString("N") + ".delta");
        File.WriteAllText(unrelated, "unowned file");
        Assert.IsTrue(File.Exists(delta));
        Assert.IsFalse(File.Exists(Path.Combine(legacy, ProductCompoundCheckpointWriter.AuthorityName)));
        var history = new ProductIndexHistory(launch.Output.Path, null, launch.AuthorizedSource, source);
        Assert.AreEqual(1, history.Reclaim(CancellationToken.None));
        Assert.IsFalse(File.Exists(delta));
        Assert.IsFalse(File.Exists(delta + ".provenance.json"));
        Assert.IsTrue(File.Exists(unrelated));
        Assert.IsTrue(File.Exists(source.DeltaPath));
    }

    [TestMethod]
    public void ContainerCapCountsStagingAndOtherVolumes()
    {
        using var fixture = new Fixture();
        const long MiB = 1024 * 1024;
        var root = fixture.Launch.Output.Path;
        var first = Directory.CreateDirectory(Path.Combine(root, "first"));
        var second = Directory.CreateDirectory(Path.Combine(root, "second"));
        using (var file = File.Create(Path.Combine(first.FullName, "a.idx"))) file.SetLength(3 * MiB);
        using (var file = File.Create(Path.Combine(second.FullName, "b.idx.tmp"))) file.SetLength(4 * MiB);
        using (ProductIndexStorage.ReserveContainer(root, MiB / 2, 16 * MiB)) { }
        var error = Assert.ThrowsExactly<InvalidDataException>(() => ProductIndexStorage.ReserveContainer(root, 2 * MiB, 16 * MiB));
        Assert.AreEqual(ProductIndexStorage.LimitReached, error.Message);
        Assert.AreEqual(ProductIndexStorage.LimitReached, ReadOnlySingleSourceOwner.CheckpointFailureCode(error));
    }

    [TestMethod] public async Task BuildRejectsImpossibleFreeReserveBeforeOpeningOrScanningVolume()
    {
        using var f=new Fixture();var parent=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);int opened=0;var phases=new List<string>();
        var launch=f.Launch with{RecordPath=null,ExplicitRebuild=true,OwnedCommit=false,CompoundCheckpointV2=false,VolumeFreeReserveBytes=long.MaxValue};
        await Assert.ThrowsExactlyAsync<ProductSourceStartException>(()=>ProductLiveSourceFactory.OpenInjectedAsync(launch,a=>a(),parent.Task,CancellationToken.None,phases.Add,new(),_=>{opened++;return new FakeVolume();}));
        Assert.AreEqual(0,opened);Assert.IsFalse(phases.Contains("building"));Assert.IsFalse(phases.Contains("persisting"));
        var budget=ProductSnapshotBudget.LoadUnderGate(launch.Output.Path);Assert.AreEqual(long.MaxValue,budget.FreeReserveBytes);Assert.AreEqual(0L,budget.ReservedBytes);Assert.AreEqual(0L,budget.Reservations);Assert.AreEqual(0,Directory.GetFiles(launch.Output.Path,"*.idx").Length);
    }
    [TestMethod] public async Task ScanBudgetFailureLeavesNoSnapshotAndClosesInjectedVolume()
    {
        using var f=new Fixture();var parent=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var launch=f.Launch with{RecordPath=null,ExplicitRebuild=true,OwnedCommit=false,CompoundCheckpointV2=false,MemoryBudgetBytes=1};
        var fake=new FakeVolume{ReportBeforeFailure=true};var metrics=new ProductFactoryMetrics();var phases=new List<string>();
        var failure=await Assert.ThrowsExactlyAsync<ProductSourceStartException>(()=>ProductLiveSourceFactory.OpenInjectedAsync(launch,a=>a(),parent.Task,CancellationToken.None,phases.Add,metrics,_=>fake));
        Assert.AreEqual("memory_budget_exceeded",failure.Code);Assert.AreEqual("building",failure.Stage);
        Assert.AreEqual(1,fake.Scanned);Assert.AreEqual(1,fake.Disposed);Assert.AreEqual(0,fake.Bound);
        Assert.IsTrue(phases.Contains("building"));Assert.IsFalse(phases.Contains("persisting"));
        Assert.AreEqual(17,metrics.Scan!.Files);Assert.AreEqual(3,metrics.Scan.Directories);
        Assert.AreEqual(0,Directory.GetFiles(launch.Output.Path,"*.idx").Length);
        var budget=ProductSnapshotBudget.LoadUnderGate(launch.Output.Path);Assert.AreEqual(0L,budget.ReservedBytes);Assert.AreEqual(0L,budget.Reservations);
    }
    [TestMethod]
    [DataRow(7L,201L,300L,0L,"journal_gap")]
    [DataRow(7L,0L,300L,201L,"journal_gap")]
    [DataRow(8L,0L,300L,0L,"journal_recreated")]
    [DataRow(7L,0L,199L,0L,"checkpoint_ahead_of_journal")]
    public async Task CompoundRestoreClassifiesJournalFailureWithoutScanningWritingOrChangingSeed(long journal,long first,long next,long lowest,string expected)
    {
        using var f=new Fixture();var parent=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var vol=new FakeVolume{Journal=new((ulong)journal,first,next,lowest)};var phases=new List<string>();
        var recordBefore=File.ReadAllBytes(f.Launch.RecordPath!);
        var e=await Assert.ThrowsExactlyAsync<ProductSourceStartException>(()=>ProductLiveSourceFactory.OpenInjectedAsync(f.Launch,a=>a(),parent.Task,CancellationToken.None,phases.Add,new(),_=>vol));
        Assert.AreEqual(expected,e.Code);Assert.AreEqual("restoring",e.Stage);Assert.IsNull(e.OsCode);
        CollectionAssert.AreEqual(new[]{"verifying","restoring"},phases.ToArray());
        Assert.AreEqual(0,vol.Scanned);Assert.AreEqual(0,vol.Bound);Assert.AreEqual(1,vol.Disposed);
        Assert.AreEqual(0L,ProductSnapshotBudget.LoadUnderGate(f.Launch.Output.Path).Reservations);
        Assert.IsFalse(File.Exists(Path.Combine(f.Launch.Output.Path,"current.compound.source.json")));
        CollectionAssert.AreEqual(recordBefore,File.ReadAllBytes(f.Launch.RecordPath!));CollectionAssert.AreEqual(f.BaseHash,SHA256.HashData(File.ReadAllBytes(f.Seed)));
    }

    [TestMethod]
    public async Task EmptyReadStillPersistsTheCaughtUpCursorAndSurvivesJournalTrimming()
    {
        using var f = new Fixture();
        var volume = new FakeVolume { Journal = new(7, 180, 240) };
        Assert.IsTrue(volume.Feed.Writer.TryWrite(BitConverter.GetBytes(240L)));
        var session = await ProductLiveSourceFactory.OpenInjectedAsync(f.Launch, a => a(),
            Task.Delay(Timeout.Infinite), CancellationToken.None, _ => {}, new(), _ => volume)
            .WaitAsync(TimeSpan.FromSeconds(8));
        await session.DisposeAsync();
        Assert.AreEqual(240L, session.Published.Cursor);
        Assert.IsNotNull(session.Published.SourceRecordPath);
        CollectionAssert.AreEqual(f.BaseHash, SHA256.HashData(File.ReadAllBytes(f.Seed)));

        var trimmed = new FakeVolume { Journal = new(7, 230, 240) };
        var next = await ProductLiveSourceFactory.OpenInjectedAsync(
            f.Launch with { RecordPath = session.Published.SourceRecordPath }, a => a(),
            Task.Delay(Timeout.Infinite), CancellationToken.None, _ => {}, new(), _ => trimmed)
            .WaitAsync(TimeSpan.FromSeconds(8));
        try
        {
            Assert.AreEqual(240L, next.RestoredAppliedUsn);
            Assert.AreEqual(0, trimmed.Scanned);
        }
        finally { await next.DisposeAsync(); }
    }

    [TestMethod]
    public async Task PartialCatchUpTimeoutClosesWithoutPublishingAndCanBeRetried()
    {
        using var f = new Fixture();
        byte[] authority = File.ReadAllBytes(f.Launch.RecordPath!);
        var volume = new FakeVolume { Journal = new(7, 180, 240) };
        Assert.IsTrue(volume.Feed.Writer.TryWrite(BitConverter.GetBytes(220L)));
        var metrics = new ProductFactoryMetrics();
        var failure = await Assert.ThrowsExactlyAsync<ProductSourceStartException>(() =>
            ProductLiveSourceFactory.OpenInjectedAsync(f.Launch, a => a(), Task.Delay(Timeout.Infinite),
                CancellationToken.None, _ => {}, metrics, _ => volume, TimeSpan.FromMilliseconds(400))
                .WaitAsync(TimeSpan.FromSeconds(6)));
        Assert.AreEqual("catching_up", failure.Stage);
        Assert.AreEqual("journal_catchup_stalled", failure.Code);
        Assert.AreEqual(50, metrics.CatchUp!.Percent);
        Assert.AreEqual(1, volume.Disposed);
        Assert.IsFalse(File.Exists(Path.Combine(f.Launch.Output.Path, "current.compound.source.json")));
        CollectionAssert.AreEqual(authority, File.ReadAllBytes(f.Launch.RecordPath!));

        var next = new FakeVolume { Journal = volume.Journal };
        Assert.IsTrue(next.Feed.Writer.TryWrite(BitConverter.GetBytes(240L)));
        var resumed = await ProductLiveSourceFactory.OpenInjectedAsync(f.Launch, a => a(), Task.Delay(Timeout.Infinite),
            CancellationToken.None, _ => {}, new(), _ => next).WaitAsync(TimeSpan.FromSeconds(6));
        await resumed.DisposeAsync();
        Assert.AreEqual(240L, resumed.Published.Cursor);
    }

    [TestMethod]
    public async Task UninterruptibleStartupReadCanRetireBeforeAnyCheckpoint()
    {
        using var f = new Fixture();
        var read = new TaskCompletionSource<byte[]>(TaskCreationOptions.RunContinuationsAsynchronously);
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var volume = new FakeVolume { Journal = new(7, 180, 240), ReadOverride = _ => { entered.TrySetResult(); return read.Task; } };
        int requestedExit = 0;
        var failure = await Assert.ThrowsExactlyAsync<ProductSourceStartException>(() =>
            ProductLiveSourceFactory.OpenInjectedAsync(f.Launch, a => a(), Task.Delay(Timeout.Infinite),
                CancellationToken.None, _ => {}, new(), _ => volume, TimeSpan.FromMilliseconds(350),
                code => { requestedExit = code; read.TrySetResult(BitConverter.GetBytes(200L)); },
                TimeSpan.FromMilliseconds(100)).WaitAsync(TimeSpan.FromSeconds(8)));
        Assert.IsTrue(entered.Task.IsCompleted);
        Assert.AreEqual("journal_catchup_stalled", failure.Code);
        Assert.AreEqual(ProductCatchUp.UnresponsiveExitCode, requestedExit);
        Assert.AreEqual(1, volume.Disposed);
        Assert.IsFalse(File.Exists(Path.Combine(f.Launch.Output.Path, "current.compound.source.json")));
        CollectionAssert.AreEqual(f.BaseHash, SHA256.HashData(File.ReadAllBytes(f.Seed)));
    }

    [TestMethod]
    public void AddedLinkLookupSurvivesReplacementAndCheckpointReload()
    {
        using var f = new Fixture();
        using var snapshot = Snapshot.Open(f.Seed);
        var delta = new DeltaOverlay(snapshot);
        const ulong frn = 950;
        delta.Upsert(frn, snapshot.RootId, "original.txt", FileRecordFlags.None, 1, 0, 0, 0);
        Assert.IsTrue(DeltaLinkOps.AddLink(delta, frn, snapshot.RootId, "sibling.txt", FileRecordFlags.None));
        Assert.IsTrue(DeltaLinkOps.AddLink(delta, 951, snapshot.RootId, "unrelated.txt", FileRecordFlags.None));
        delta.Upsert(frn, snapshot.RootId, "renamed.txt", FileRecordFlags.None, 1, 0, 0, 0);
        DeltaLinkOps.UpdateMetadata(delta, frn, 38, 1, 2, 3);
        string checkpoint = f.Seed + ".links.delta";
        delta.SaveCheckpoint(checkpoint, f.BaseHash, 200);
        var loaded = DeltaOverlay.LoadCheckpoint(snapshot, checkpoint, f.BaseHash).Overlay;
        CollectionAssert.AreEqual(new[] { "renamed.txt", "sibling.txt" }, loaded.AddedForId(frn).Select(r => r.Name).ToArray());
        Assert.IsTrue(loaded.AddedForId(frn).All(r => r.Size == 38));
        Assert.IsTrue(DeltaLinkOps.RemoveLink(loaded, frn, snapshot.RootId, "renamed.txt"));
        Assert.IsTrue(loaded.TryGetPathForFrn(frn, out var path));
        Assert.IsTrue(path.EndsWith("sibling.txt", StringComparison.Ordinal));
        Assert.AreEqual(0L, loaded.AddedForId(951).Single().Size);
    }
    [TestMethod] public async Task ExpiredSelectedV1AuthoritySurvivesRefusedCompoundResume()
    {
        using var f=new Fixture();string v1=Path.Combine(Path.GetDirectoryName(f.Seed)!,"current.source.json");
        using var compound=System.Text.Json.JsonDocument.Parse(File.ReadAllBytes(f.Launch.RecordPath!));
        File.WriteAllText(v1,compound.RootElement.GetProperty("baseline_v1").GetRawText());byte[] before=File.ReadAllBytes(v1);
        var launch=f.Launch with{RecordPath=v1,AllowVerifiedPrevious=false};
        var vol=new FakeVolume{Journal=new(7,101,300)};var phases=new List<string>();
        var e=await Assert.ThrowsExactlyAsync<ProductSourceStartException>(()=>ProductLiveSourceFactory.OpenInjectedAsync(launch,a=>a(),Task.Delay(Timeout.Infinite),CancellationToken.None,phases.Add,new(),_=>vol));
        Assert.AreEqual("journal_gap",e.Code);Assert.AreEqual("restoring",e.Stage);Assert.AreEqual(0,vol.Scanned);Assert.AreEqual(0,vol.Bound);Assert.AreEqual(1,vol.Disposed);
        Assert.AreEqual(0L,ProductSnapshotBudget.LoadUnderGate(launch.Output.Path).Reservations);
        CollectionAssert.AreEqual(before,File.ReadAllBytes(v1));CollectionAssert.AreEqual(f.BaseHash,SHA256.HashData(File.ReadAllBytes(f.Seed)));
        using var saved=Snapshot.Open(f.Seed);Assert.AreEqual(100L,saved.NextUsn);Assert.IsTrue(saved.IsComplete);
    }
    [TestMethod] public async Task CompoundFactoryUsesRestoredCursorTransfersLifetimeAndRestarts()
    {
        using var f=new Fixture();var parent=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);var transport=new FakeVolume();
        string? fixedBinding=null;var session=await ProductLiveSourceFactory.OpenInjectedAsync(f.Launch,a=>a(),parent.Task,CancellationToken.None,_=>{},new(),_=>transport).WaitAsync(TimeSpan.FromSeconds(8));
        try{fixedBinding=System.Text.Json.JsonSerializer.Serialize(CompoundProtocolBinding.From(session.RestoredCompound!));Assert.AreEqual(200L,session.RestoredAppliedUsn);Assert.AreEqual(200L,session.Published.Cursor);Assert.AreEqual(1,session.QueryBuffer(l=>new[]{(byte)(l.Read((_,d)=>d.Exists(90))?1:0)})[0]);Assert.AreEqual(0,transport.Scanned);}
        finally{await session.DisposeAsync();}
        Assert.AreEqual(fixedBinding,System.Text.Json.JsonSerializer.Serialize(CompoundProtocolBinding.From(session.RestoredCompound!)));Assert.AreEqual(1,transport.Disposed);Assert.AreEqual(f.Seed,session.Published.SnapshotPath);Assert.AreEqual(0,Directory.GetFiles(f.Launch.Output.Path,"*.idx").Length);CollectionAssert.AreEqual(f.BaseHash,SHA256.HashData(File.ReadAllBytes(f.Seed)));
        var reopened=f.Launch with{RecordPath=session.Published.SourceRecordPath,OwnedCommit=true};var nextTransport=new FakeVolume();
        var next=await ProductLiveSourceFactory.OpenInjectedAsync(reopened,a=>a(),parent.Task,CancellationToken.None,_=>{},new(),_=>nextTransport).WaitAsync(TimeSpan.FromSeconds(8));
        try{Assert.AreEqual(200L,next.Published.Cursor);Assert.AreEqual(200L,next.RestoredAppliedUsn);Assert.IsTrue(next.IsQueryAvailable);}
        finally{await next.DisposeAsync();}
    }
    [TestMethod] public async Task CompoundLaunchRequiresBudgetAndExistingSeedBeforeVolumeOpen()
    {
        using var f=new Fixture();var parent=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);int opened=0;
        foreach(var invalid in new[]{f.Launch with{SnapshotWriteBudgetBytes=null},f.Launch with{RecordPath=null},f.Launch with{ExplicitRebuild=true}})
        {
            await Assert.ThrowsExactlyAsync<ProductSourceStartException>(()=>ProductLiveSourceFactory.OpenInjectedAsync(invalid,a=>a(),parent.Task,CancellationToken.None,_=>{},new(),_=>{opened++;return new FakeVolume();}));
        }
        Assert.AreEqual(0,opened);
    }    [TestMethod] public async Task AuthenticatedControlPipeAdvertisesBindingOnlyAfterRestoration()
    {
        using var f=new Fixture();using var identity=System.Security.Principal.WindowsIdentity.GetCurrent();string sid=identity.User!.Value;
        using var caller=new FilesMate.Lertaro.ProductContract.OrdinaryPipeVisibility((uint)Environment.ProcessId,sid);string query="FilesMate-Lertaro-QA-"+Guid.NewGuid().ToString("N"),control="FilesMate-Lertaro-QA-"+Guid.NewGuid().ToString("N");var nonce=Guid.NewGuid();
        var parent=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);var fake=new FakeVolume{Journal=new(7,180,240)};var metrics=new ProductFactoryMetrics();
        await using var endpoint=new Lertaro.Core.ReadOnlyProductLiveEndpoint(query,control,sid,f.Launch.AuthorizedSource.SourceId,@"C:\",nonce,1,FilesMate.Lertaro.ProductContract.MetadataVisibilityMode.ExplicitOwnerAuthorizedMetadata,caller,null,parent.Task,
            (writer,cancel,phase)=>ProductLiveSourceFactory.OpenInjectedAsync(f.Launch,a=>writer.Run(a),parent.Task,cancel,phase,metrics,_=>fake),true,metrics);
        using var timeout=new CancellationTokenSource(TimeSpan.FromSeconds(15));
        async Task<System.Text.Json.JsonDocument> Exchange(byte command)
        {
            using var pipe=new System.IO.Pipes.NamedPipeClientStream(".",control,System.IO.Pipes.PipeDirection.InOut,System.IO.Pipes.PipeOptions.Asynchronous,System.Security.Principal.TokenImpersonationLevel.Impersonation);
            await pipe.ConnectAsync(5000,timeout.Token);byte[] header=new byte[49];"LQL1"u8.CopyTo(header);nonce.ToByteArray().CopyTo(header,4);System.Buffers.Binary.BinaryPrimitives.WriteUInt64LittleEndian(header.AsSpan(20),1);header[48]=command;
            await pipe.WriteAsync(header,timeout.Token);await pipe.FlushAsync(timeout.Token);byte[] reply=new byte[36];await pipe.ReadExactlyAsync(reply,timeout.Token);Assert.IsTrue(reply.AsSpan(0,4).SequenceEqual("LQR1"u8));Assert.AreEqual(0,System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(reply.AsSpan(20)));int length=System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(reply.AsSpan(32));Assert.IsTrue(length>0&&length<65536);byte[] body=new byte[length];await pipe.ReadExactlyAsync(body,timeout.Token);return System.Text.Json.JsonDocument.Parse(body);
        }
        using(var initial=await Exchange(1)){Assert.IsFalse(initial.RootElement.GetProperty("ready").GetBoolean());Assert.AreEqual(System.Text.Json.JsonValueKind.Null,initial.RootElement.GetProperty("compound_binding").ValueKind);Assert.AreEqual("base_delta_v2",initial.RootElement.GetProperty("checkpoint_mode").GetString());}
        using(var start=await Exchange(2)){}
        await fake.Feed.Writer.WriteAsync(BitConverter.GetBytes(220L),timeout.Token);
        while(true){using var status=await Exchange(1);var root=status.RootElement;
            if(root.GetProperty("sync_progress_percent").ValueKind==System.Text.Json.JsonValueKind.Number&&root.GetProperty("sync_progress_percent").GetInt32()==50){
                Assert.AreEqual("catching_up",root.GetProperty("phase").GetString());Assert.IsFalse(root.GetProperty("ready").GetBoolean());break;}
            if(root.GetProperty("phase").GetString()=="needs_attention")Assert.Fail(root.GetRawText());await Task.Delay(20,timeout.Token);}
        Assert.IsFalse(File.Exists(Path.Combine(f.Launch.Output.Path,"current.compound.source.json")));
        await fake.Feed.Writer.WriteAsync(BitConverter.GetBytes(240L),timeout.Token);
        while(true){using var status=await Exchange(1);if(status.RootElement.GetProperty("ready").GetBoolean()){
            Assert.IsTrue(status.RootElement.GetProperty("compound_checkpoint_v2").GetBoolean());Assert.AreEqual(200L,status.RootElement.GetProperty("restored_applied_usn").GetInt64());
            using var record=File.OpenRead(f.Launch.RecordPath!);var expected=CompoundProtocolBinding.From(ProductSourceRecord.LoadCompatible(record));
            Assert.IsTrue(System.Text.Json.Nodes.JsonNode.DeepEquals(System.Text.Json.Nodes.JsonNode.Parse(System.Text.Json.JsonSerializer.Serialize(expected)),System.Text.Json.Nodes.JsonNode.Parse(status.RootElement.GetProperty("compound_binding").GetRawText())));break;}
            if(status.RootElement.GetProperty("phase").GetString()=="needs_attention")Assert.Fail(status.RootElement.GetRawText());await Task.Delay(10,timeout.Token);}
        long sampled=-1; uint vol=f.Launch.AuthorizedSource.Serial32; async Task<List<string>> Query(string text,int expectedStatus=0,string? dir=null,ulong obj=0,int limit=5,long? pinned=null,uint? volume=null) {
            var ct=timeout.Token;
            using var body=new MemoryStream();await Lertaro.Core.Wire.SearchRequestBinarySerializer.WriteSearchRequestAsync(body,new Lertaro.Core.Wire.SearchRequestMessage {Id=dir==null?Lertaro.Core.Wire.SearchRequestId.Search:Lertaro.Core.Wire.SearchRequestId.ProductBoundSearchDir,DirectoryFilter=dir,DirectoryVolume=volume??vol,DirectoryObject=obj,Query=text,ExactMatch=true,Limit=limit},ct);
            using var pipe=new System.IO.Pipes.NamedPipeClientStream(".",query,System.IO.Pipes.PipeDirection.InOut,System.IO.Pipes.PipeOptions.Asynchronous,System.Security.Principal.TokenImpersonationLevel.Impersonation);
            await pipe.ConnectAsync(5000,ct);byte[] header=new byte[49];"LQL1"u8.CopyTo(header);nonce.ToByteArray().CopyTo(header,4);System.Buffers.Binary.BinaryPrimitives.WriteUInt64LittleEndian(header.AsSpan(20),1);header[48]=5;System.Buffers.Binary.BinaryPrimitives.WriteInt64LittleEndian(header.AsSpan(36),pinned??(dir==null?0:sampled));System.Buffers.Binary.BinaryPrimitives.WriteInt32LittleEndian(header.AsSpan(44),(int)body.Length);
            await pipe.WriteAsync(header,ct);await pipe.WriteAsync(body.ToArray(),ct);await pipe.FlushAsync(ct);
            byte[] reply=new byte[36];await pipe.ReadExactlyAsync(reply,ct);Assert.IsTrue(reply.AsSpan(0,4).SequenceEqual("LQR1"u8));Assert.AreEqual(expectedStatus,System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(reply.AsSpan(20)));
            int length=System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(reply.AsSpan(32));Assert.IsTrue(length>=0&&length<65536);byte[] bytes=new byte[length];await pipe.ReadExactlyAsync(bytes,ct);
            var names=new List<string>();if(expectedStatus==0){sampled=System.Buffers.Binary.BinaryPrimitives.ReadInt64LittleEndian(reply.AsSpan(24));using var reader=new MemoryStream(bytes);await Lertaro.Core.Wire.SearchResponseBinarySerializer.ReadAsync(reader,row=>names.Add(row.Name),ct);}return names;
        }
        CollectionAssert.AreEquivalent(new[]{"2025 中国历史笔记.pdf","历史 2025 原文.txt"},(await Query("历史 2025")).ToArray());
        CollectionAssert.AreEquivalent(new[]{"2025 中国历史笔记.pdf"},(await Query("历史 2025 ext:pdf")).ToArray());
        CollectionAssert.AreEquivalent(new[]{"历史 2025 原文.txt"},(await Query("\"历史 2025\"")).ToArray());
        Assert.AreEqual(0,(await Query("历史 2025 ext:docx")).Count);
        const string d=@"C:\考研资料",sib=@"C:\考研资料-备份",sub=@"C:\考研资料\子目录";
        CollectionAssert.AreEquivalent(new[]{"scope needle parent.txt","scope needle nested.txt"},(await Query("needle scope",0,d,500)).ToArray());
        CollectionAssert.AreEquivalent(new[]{"scope needle nested.txt"},(await Query("scope needle",0,sub,502,1)).ToArray());
        CollectionAssert.AreEquivalent(new[]{"scope needle sibling.txt"},(await Query("scope needle",0,sib,501,1)).ToArray());Assert.AreEqual(0,(await Query("sibling",0,d,500)).Count);
        await Query("scope OR needle",2,d,500);await Query("needle",5,d,501);await Query("needle",5,d,500,1,null,unchecked(vol+1));await Query("needle",5,@"Z:\考研资料",500);await Query("needle",5,@"C:\未入索引",500);await Query("needle",1,d,500,1,sampled+1);
        await Query("size:4",2);await Query("历史 OR 2025",2); Assert.AreEqual(0,fake.Scanned);
        using(var stop=await Exchange(3)){}await endpoint.Completion.WaitAsync(timeout.Token);Assert.AreEqual(1,fake.Disposed);
    }    [TestMethod] public async Task NonOwnedLegacySeedCannotChangeIntoV2BetweenCaptureAndPinnedRestore()
    {
        using var f=new Fixture();byte[] compound=File.ReadAllBytes(f.Launch.RecordPath!);CompoundSourceRecord record;using(var input=new MemoryStream(compound))record=ProductSourceRecord.LoadCompatible(input);
        string seed=Path.Combine(Path.GetDirectoryName(f.Seed)!,"legacy-import.json");File.WriteAllBytes(seed,new CompoundSourceRecord(record.Baseline,record.Baseline.Generation,null,null,record.Baseline.Cursor).Serialize());
        var launch=f.Launch with{OwnedCommit=false,AllowVerifiedPrevious=false,RecordPath=seed};var parent=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);var fake=new FakeVolume();int opens=0;
        await Assert.ThrowsExactlyAsync<ProductSourceStartException>(()=>ProductLiveSourceFactory.OpenInjectedAsync(launch,a=>a(),parent.Task,CancellationToken.None,_=>{},new(),_=>{opens++;File.WriteAllBytes(seed,compound);return fake;}));
        Assert.AreEqual(1,opens);Assert.AreEqual(0,fake.Scanned);Assert.AreEqual(0,fake.Bound);Assert.AreEqual(1,fake.Disposed);
    }}
