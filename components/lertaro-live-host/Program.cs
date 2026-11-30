return args.FirstOrDefault() switch
{
    "--live-batch-v1" => await BatchApproval.RunAsync(args),
    "--scheduled-bootstrap" => await ScheduledResume.RunAsync(args),
    _ => await Lertaro.Core.ReadOnlyProductBootstrap.RunAsync(args),
};
