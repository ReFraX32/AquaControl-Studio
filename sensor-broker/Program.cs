using System.IO.Pipes;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using LibreHardwareMonitor.Hardware;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;

namespace AquaControl.SensorBroker;

internal static class Program
{
    public const string PipeName = "AquaControl.SensorBroker.v1";
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        DefaultIgnoreCondition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull,
    };

    private static int Main(string[] args)
    {
        string? sid = ReadOption(args, "--allowed-sid");
        bool validSid;
        try
        {
            _ = sid is null ? throw new ArgumentException() : new SecurityIdentifier(sid);
            validSid = true;
        }
        catch (ArgumentException)
        {
            validSid = false;
        }
        if (!validSid || sid is null)
        {
            Console.Error.WriteLine("A valid --allowed-sid is required.");
            return 2;
        }

        try
        {
            Host.CreateDefaultBuilder(Array.Empty<string>())
                .UseWindowsService(options => options.ServiceName = "AquaControl Sensor Broker")
                .ConfigureServices((_, services) =>
                {
                    services.AddSingleton(new FanSensorReader());
                    services.AddHostedService(_ => new PipeWorker(sid));
                })
                .Build()
                .Run();
            return 0;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine(error);
            return 1;
        }
    }

    private static string? ReadOption(string[] args, string option)
    {
        for (int index = 0; index + 1 < args.Length; index++)
        {
            if (args[index].Equals(option, StringComparison.OrdinalIgnoreCase))
                return args[index + 1];
        }
        return null;
    }

    internal static string Serialize(FanReading reading) => JsonSerializer.Serialize(reading, JsonOptions);
}

internal sealed record FanReading(double? FanRpm, string? FanRpmSource, string Status);

internal sealed class PipeWorker(string allowedSid) : BackgroundService
{
    private readonly SecurityIdentifier _allowedUser = new(allowedSid);

    protected override async Task ExecuteAsync(CancellationToken stoppingToken)
    {
        using var reader = new FanSensorReader();
        while (!stoppingToken.IsCancellationRequested)
        {
            try
            {
                using var pipe = CreatePipe();
                await pipe.WaitForConnectionAsync(stoppingToken);
                using var input = new StreamReader(pipe, Encoding.UTF8, false, 512, leaveOpen: true);
                using var output = new StreamWriter(pipe, new UTF8Encoding(false), 512, leaveOpen: true)
                {
                    AutoFlush = true,
                };

                string? request = await input.ReadLineAsync(stoppingToken);
                FanReading response = request == "READ_RPM"
                    ? reader.Read()
                    : new FanReading(null, null, "Unsupported request");
                await output.WriteLineAsync(Program.Serialize(response));
            }
            catch (OperationCanceledException) when (stoppingToken.IsCancellationRequested)
            {
                return;
            }
            catch
            {
                await Task.Delay(250, stoppingToken);
            }
        }
    }

    private NamedPipeServerStream CreatePipe()
    {
        var security = new PipeSecurity();
        security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        security.AddAccessRule(new PipeAccessRule(
            _allowedUser,
            PipeAccessRights.ReadWrite,
            AccessControlType.Allow));
        security.AddAccessRule(new PipeAccessRule(
            new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null),
            PipeAccessRights.FullControl,
            AccessControlType.Allow));
        security.AddAccessRule(new PipeAccessRule(
            new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null),
            PipeAccessRights.FullControl,
            AccessControlType.Allow));

        return NamedPipeServerStreamAcl.Create(
            Program.PipeName,
            PipeDirection.InOut,
            maxNumberOfServerInstances: 1,
            PipeTransmissionMode.Byte,
            PipeOptions.Asynchronous,
            inBufferSize: 1024,
            outBufferSize: 1024,
            pipeSecurity: security);
    }
}

internal sealed class FanSensorReader : IDisposable
{
    private readonly Computer _computer = new()
    {
        IsCpuEnabled = true,
        IsMotherboardEnabled = true,
        IsGpuEnabled = false,
    };
    private readonly UpdateVisitor _visitor = new();
    private bool _opened;

    public FanReading Read()
    {
        try
        {
            // This machine's cooler/pump RPM is provided by ASUS AIC2. Prefer
            // that named read-only property over generic Super I/O Fan #1,
            // which can exist but report a stale/unused zero channel.
            var asus = ReadAsusAic2();
            if (asus is double asusRpm && asusRpm > 0)
                return new FanReading(asusRpm, "ASUS AIC2 RPM", "ASUS AIC2 RPM available");

            if (!_opened)
            {
                _computer.Open();
                _opened = true;
            }
            _computer.Accept(_visitor);

            var candidates = Flatten(_computer.Hardware)
                .Where(item => item.Sensor.SensorType == SensorType.Fan)
                .Select(item => (item.Sensor, Value: Number(item.Sensor.Value), Score: Score(item.Hardware, item.Sensor)))
                .Where(item => item.Value is not null && item.Score > 0)
                .OrderByDescending(item => item.Score)
                .FirstOrDefault();

            if (candidates.Sensor is not null && candidates.Value is double rpm)
                return new FanReading(rpm, $"{candidates.Sensor.Hardware.Name} · {candidates.Sensor.Name}", "LibreHardwareMonitor CPU cooler or motherboard RPM");

            return asus is double fallbackRpm
                ? new FanReading(fallbackRpm, "ASUS AIC2 RPM", "ASUS AIC2 RPM available")
                : new FanReading(null, null, "No CPU cooler or motherboard fan tachometer was returned by the privileged readers");
        }
        catch (Exception error)
        {
            return new FanReading(null, null, $"Sensor read failed: {error.GetType().Name}");
        }
    }

    public void Dispose()
    {
        if (_opened) _computer.Close();
    }

    private static double? ReadAsusAic2()
    {
        object? manager = null;
        try
        {
            Type? type = Type.GetTypeFromProgID("AsusFanControlService.FanControlManager", throwOnError: false);
            if (type is null) return null;
            manager = Activator.CreateInstance(type);
            object? value = type.InvokeMember(
                "GetAic2Rpm",
                BindingFlags.GetProperty,
                binder: null,
                target: manager,
                args: null);
            double rpm = Convert.ToDouble(value, System.Globalization.CultureInfo.InvariantCulture);
            return double.IsFinite(rpm) && rpm is >= 0 and <= 65_535 ? rpm : null;
        }
        catch (COMException)
        {
            return null;
        }
        catch (TargetInvocationException)
        {
            return null;
        }
        catch (InvalidCastException)
        {
            return null;
        }
        finally
        {
            if (manager is not null && Marshal.IsComObject(manager))
                Marshal.FinalReleaseComObject(manager);
        }
    }

    private static int Score(IHardware hardware, ISensor sensor)
    {
        if (hardware.HardwareType is not (
            HardwareType.Cpu or HardwareType.Motherboard or HardwareType.SuperIO or HardwareType.EmbeddedController)) return 0;
        string name = $"{hardware.Name} {sensor.Name}".ToLowerInvariant();
        if (name.Contains("pump")) return 120;
        if (name.Contains("cpu fan")) return 100;
        if (name.Contains("fan")) return 60;
        return 0;
    }

    private static double? Number(float? value)
    {
        if (value is null || !float.IsFinite(value.Value)) return null;
        double number = value.Value;
        return number is >= 0 and <= 65_535 ? number : null;
    }

    private static IEnumerable<(IHardware Hardware, ISensor Sensor)> Flatten(IEnumerable<IHardware> hardware)
    {
        foreach (IHardware item in hardware)
        {
            foreach (ISensor sensor in item.Sensors)
                yield return (item, sensor);
            foreach (var child in Flatten(item.SubHardware))
                yield return child;
        }
    }

    private sealed class UpdateVisitor : IVisitor
    {
        public void VisitComputer(IComputer computer) => computer.Traverse(this);
        public void VisitHardware(IHardware hardware)
        {
            hardware.Update();
            foreach (IHardware child in hardware.SubHardware) child.Accept(this);
        }
        public void VisitSensor(ISensor sensor) { }
        public void VisitParameter(IParameter parameter) { }
    }
}
