using System.Diagnostics;
using System.Text.Json;
using LibreHardwareMonitor.Hardware;

namespace AquaControl.SensorAgent;

internal static class Program
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        DefaultIgnoreCondition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull,
    };

    private static int Main(string[] args)
    {
        int parentPid = ReadParentPid(args);
        if (parentPid <= 0)
        {
            Console.Error.WriteLine("--parent-pid is required");
            return 2;
        }

        Console.OutputEncoding = new System.Text.UTF8Encoding(encoderShouldEmitUTF8Identifier: false);
        Console.CancelKeyPress += (_, eventArgs) => eventArgs.Cancel = true;

        Computer? computer = null;
        bool hadPawnIo = IsPawnIoInstalled();
        try
        {
            computer = CreateComputer();
            computer.Open();
            var visitor = new UpdateVisitor();

            while (ParentIsRunning(parentPid))
            {
                bool hasPawnIo = IsPawnIoInstalled();
                if (hasPawnIo && !hadPawnIo)
                {
                    // Reopen after the user explicitly installs the optional driver.
                    computer.Close();
                    computer = CreateComputer();
                    computer.Open();
                }
                hadPawnIo = hasPawnIo;

                try
                {
                    computer.Accept(visitor);
                    WriteSnapshot(computer, hasPawnIo, null);
                }
                catch (Exception error)
                {
                    WriteSnapshot(computer, hasPawnIo, error.GetType().Name);
                }

                Thread.Sleep(1000);
            }
        }
        catch (Exception error)
        {
            WriteSnapshot(computer, IsPawnIoInstalled(), error.GetType().Name);
            return 1;
        }
        finally
        {
            computer?.Close();
        }

        return 0;
    }

    private static Computer CreateComputer() => new()
    {
        IsCpuEnabled = true,
        IsGpuEnabled = true,
        IsMotherboardEnabled = true,
    };

    private static void WriteSnapshot(Computer? computer, bool pawnIoInstalled, string? error)
    {
        var sensors = computer is null
            ? Enumerable.Empty<(IHardware Hardware, ISensor Sensor)>()
            : Flatten(computer.Hardware);

        var cpu = sensors
            .Where(item => item.Hardware.HardwareType == HardwareType.Cpu &&
                           item.Sensor.SensorType == SensorType.Temperature)
            .Select(item => (item.Sensor, Value: Number(item.Sensor.Value), Score: ScoreCpuTemperature(item.Sensor)))
            .Where(item => item.Value is not null && item.Score > 0)
            .OrderByDescending(item => item.Score)
            .FirstOrDefault();

        var gpuHardware = sensors
            .Where(item => IsGpu(item.Hardware.HardwareType))
            .Select(item => item.Hardware)
            .Distinct()
            .OrderBy(hardware => GpuPriority(hardware.HardwareType))
            .FirstOrDefault();

        var gpuSensors = gpuHardware is null
            ? Enumerable.Empty<(IHardware Hardware, ISensor Sensor)>()
            : Flatten(new[] { gpuHardware });

        var gpuTemperature = gpuSensors
            .Where(item => item.Sensor.SensorType == SensorType.Temperature)
            .Select(item => (item.Sensor, ScoreGpuTemperature(item.Sensor)))
            .Where(item => item.Item1.Value is not null && item.Item2 > 0)
            .OrderByDescending(item => item.Item2)
            .FirstOrDefault();

        var gpuLoad = BestNamedSensor(gpuSensors, SensorType.Load, "gpu core", "gpu");
        var gpuClock = BestNamedSensor(gpuSensors, SensorType.Clock, "gpu core", "graphics");
        var gpuFan = BestNamedSensor(gpuSensors, SensorType.Fan, "fan", "gpu");

        var fan = sensors
            .Where(item => item.Sensor.SensorType == SensorType.Fan)
            .Select(item => (item.Hardware, item.Sensor, ScoreFan(item.Hardware, item.Sensor)))
            .Where(item => item.Sensor.Value is not null && item.Item3 > 0)
            .OrderByDescending(item => item.Item3)
            .FirstOrDefault();

        var gpu = gpuHardware;
        var snapshot = new SensorSnapshot
        {
            CpuTemperatureC = cpu.Value,
            CpuTemperatureSource = cpu.Sensor is null ? null : SourceName(cpu.Sensor),
            GpuTemperatureC = Number(gpuTemperature.Sensor?.Value),
            GpuTemperatureSource = gpuTemperature.Sensor is null ? null : SourceName(gpuTemperature.Sensor),
            GpuUsagePct = Number(gpuLoad?.Value),
            GpuFrequencyMhz = Number(gpuClock?.Value),
            GpuFanRpm = Number(gpuFan?.Value),
            GpuProvider = gpu is null ? null : GpuName(gpu),
            FanRpm = Number(fan.Sensor?.Value),
            FanRpmSource = fan.Sensor is null ? null : SourceName(fan.Sensor),
            PawnIoInstalled = pawnIoInstalled,
            Status = error is not null
                ? $"sensor read error: {error}"
                : cpu.Value is not null
                    ? "ok"
                    : pawnIoInstalled
                        ? "PawnIO is installed, but the local sensor bridge returned no valid CPU temperature"
                        : "CPU temperature unavailable · optional PawnIO driver is not installed",
        };

        try
        {
            Console.WriteLine(JsonSerializer.Serialize(snapshot, JsonOptions));
            Console.Out.Flush();
        }
        catch (IOException)
        {
            Environment.Exit(0);
        }
    }

    private static IEnumerable<(IHardware Hardware, ISensor Sensor)> Flatten(IEnumerable<IHardware> hardware)
    {
        foreach (IHardware item in hardware)
        {
            foreach (ISensor sensor in item.Sensors)
            {
                yield return (item, sensor);
            }

            foreach (var child in Flatten(item.SubHardware))
            {
                yield return child;
            }
        }
    }

    private static ISensor? BestNamedSensor(
        IEnumerable<(IHardware Hardware, ISensor Sensor)> sensors,
        SensorType type,
        params string[] preferredNames)
    {
        return sensors
            .Where(item => item.Sensor.SensorType == type && item.Sensor.Value is not null)
            .Select(item => (item.Sensor, ScoreName(item.Sensor.Name, preferredNames)))
            .Where(item => item.Item2 > 0)
            .OrderByDescending(item => item.Item2)
            .Select(item => item.Sensor)
            .FirstOrDefault();
    }

    private static int ScoreCpuTemperature(ISensor sensor)
    {
        string name = sensor.Name.ToLowerInvariant();
        if (name.Contains("package")) return 120;
        if (name.Contains("tctl") || name.Contains("tdie")) return 115;
        if (name.Contains("core")) return 80;
        if (name.Contains("cpu")) return 70;
        return 1;
    }

    private static int ScoreGpuTemperature(ISensor sensor)
    {
        string name = sensor.Name.ToLowerInvariant();
        if (name.Contains("core") || name.Contains("edge")) return 120;
        if (name.Contains("temperature")) return 100;
        if (name.Contains("hot spot") || name.Contains("hotspot") || name.Contains("junction")) return 60;
        return 1;
    }

    private static int ScoreFan(IHardware hardware, ISensor sensor)
    {
        if (IsGpu(hardware.HardwareType)) return 0;
        string label = $"{hardware.Name} {sensor.Name}".ToLowerInvariant();
        if (label.Contains("pump")) return 120;
        if (label.Contains("cpu fan")) return 100;
        if (label.Contains("fan")) return 60;
        return 0;
    }

    private static int ScoreName(string name, IReadOnlyList<string> preferredNames)
    {
        string normalized = name.ToLowerInvariant();
        for (int index = 0; index < preferredNames.Count; index++)
        {
            if (normalized.Contains(preferredNames[index])) return preferredNames.Count - index;
        }
        return 1;
    }

    private static bool IsGpu(HardwareType type) => type is
        HardwareType.GpuNvidia or HardwareType.GpuAmd or HardwareType.GpuIntel;

    private static int GpuPriority(HardwareType type) => type switch
    {
        HardwareType.GpuNvidia => 0,
        HardwareType.GpuAmd => 1,
        HardwareType.GpuIntel => 2,
        _ => 3,
    };

    private static string GpuName(IHardware hardware) => hardware.HardwareType switch
    {
        HardwareType.GpuNvidia => $"NVIDIA · {hardware.Name}",
        HardwareType.GpuAmd => $"AMD Radeon · {hardware.Name}",
        HardwareType.GpuIntel => $"Intel Graphics · {hardware.Name}",
        _ => hardware.Name,
    };

    private static string SourceName(ISensor sensor) => $"{sensor.Hardware.Name} · {sensor.Name}";

    private static double? Number(float? value)
    {
        if (value is null || !float.IsFinite(value.Value)) return null;
        double number = value.Value;
        return number is >= 1 and <= 125 ? number : null;
    }

    private static bool IsPawnIoInstalled()
    {
        try
        {
            using var key = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(
                @"SYSTEM\CurrentControlSet\Services\PawnIO",
                writable: false);
            return key is not null;
        }
        catch (System.Security.SecurityException)
        {
            return false;
        }
    }

    private static bool ParentIsRunning(int pid)
    {
        try
        {
            using Process parent = Process.GetProcessById(pid);
            return !parent.HasExited;
        }
        catch (ArgumentException)
        {
            return false;
        }
        catch (InvalidOperationException)
        {
            return false;
        }
    }

    private static int ReadParentPid(string[] args)
    {
        for (int index = 0; index + 1 < args.Length; index++)
        {
            if (args[index] == "--parent-pid" && int.TryParse(args[index + 1], out int pid))
            {
                return pid;
            }
        }
        return 0;
    }

    private sealed class SensorSnapshot
    {
        public double? CpuTemperatureC { get; init; }
        public string? CpuTemperatureSource { get; init; }
        public double? GpuTemperatureC { get; init; }
        public string? GpuTemperatureSource { get; init; }
        public double? GpuUsagePct { get; init; }
        public double? GpuFrequencyMhz { get; init; }
        public double? GpuFanRpm { get; init; }
        public string? GpuProvider { get; init; }
        public double? FanRpm { get; init; }
        public string? FanRpmSource { get; init; }
        public bool PawnIoInstalled { get; init; }
        public string Status { get; init; } = "ok";
    }

    private sealed class UpdateVisitor : IVisitor
    {
        public void VisitComputer(IComputer computer) => computer.Traverse(this);

        public void VisitHardware(IHardware hardware)
        {
            hardware.Update();
            foreach (IHardware subHardware in hardware.SubHardware)
            {
                subHardware.Accept(this);
            }
        }

        public void VisitSensor(ISensor sensor) { }

        public void VisitParameter(IParameter parameter) { }
    }
}
