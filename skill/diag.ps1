# Checking this computer
# (compact, read-only; the first line is shown to the owner)
$ErrorActionPreference='SilentlyContinue'
$o=Get-CimInstance Win32_OperatingSystem; $c=Get-CimInstance Win32_ComputerSystem; $p=Get-CimInstance Win32_Processor|select -First 1
"$($o.Caption) $($o.BuildNumber) | $($c.Model) | $($p.Name.Trim()) load $($p.LoadPercentage)% | up $([int]((Get-Date)-$o.LastBootUpTime).TotalHours)h | as $(whoami)"
"RAM free {0:n1}/{1:n1} GB" -f ($o.FreePhysicalMemory/1MB),($o.TotalVisibleMemorySize/1MB)
"disks: "+((Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3'|%{"{0} {1:n0}/{2:n0}GB free" -f $_.DeviceID,($_.FreeSpace/1GB),($_.Size/1GB)}) -join ', ')
$bad=Get-PhysicalDisk|? HealthStatus -ne 'Healthy'; if($bad){"UNHEALTHY: "+($bad.FriendlyName -join ', ')}
"net: "+((Get-NetIPConfiguration|? IPv4DefaultGateway|%{"$($_.InterfaceAlias) $($_.IPv4Address.IPAddress) gw $($_.IPv4DefaultGateway.NextHop)"}) -join ', ')
$d=Get-CimInstance Win32_PnPEntity -Filter 'ConfigManagerErrorCode<>0'; if($d){"device errors: "+(($d|select -First 8|%{"$($_.Name) ($($_.ConfigManagerErrorCode))"}) -join ', ')}
$s=Get-CimInstance Win32_Service -Filter "StartMode='Auto' and State<>'Running' and ExitCode<>0 and ExitCode<>1077"; if($s){"failed services: "+(($s|select -First 12|%{"$($_.Name) ($($_.ExitCode))"}) -join ', ')}
$v=Get-CimInstance -Namespace root/SecurityCenter2 AntiVirusProduct; $m=Get-MpComputerStatus
"antivirus: $(($v.displayName|sort -u) -join ', ')"+$(if($m){"; Defender on=$($m.RealTimeProtectionEnabled), signatures $($m.AntivirusSignatureAge) d old, threats found: $(@(Get-MpThreat).Count)"})
"last Windows update: $((Get-HotFix|? InstalledOn|sort InstalledOn|select -Last 1).InstalledOn.ToString('yyyy-MM-dd')) | firewall off: $((Get-NetFirewallProfile|? Enabled -ne 'True').Name -join ',')"
$x=@(Get-WinEvent -FilterHashtable @{LogName='System';Id=41,1001;ProviderName='Microsoft-Windows-Kernel-Power','Microsoft-Windows-WER-SystemErrorReporting';StartTime=(Get-Date).AddDays(-30)}); if($x){"crashes or power losses, 30 d: $($x.Count), last $($x[0].TimeCreated.ToString('yyyy-MM-dd HH:mm'))"}
if(Get-PhysicalDisk|? MediaType -eq 'HDD'){'has a mechanical disk (slow start is normal)'}
$b=Get-CimInstance -Namespace root/wmi BatteryFullChargedCapacity|select -First 1; if($b){$q=Get-WmiObject -Namespace root/wmi BatteryStaticData|select -First 1; if($q.DesignedCapacity){"battery: $([int](100*$b.FullChargedCapacity/$q.DesignedCapacity))% of its original capacity"}}
$r=Get-Printer|? {$_.PrinterStatus -ne 'Normal' -or $_.JobCount}; if($r){"printers with a problem or a queue: "+(($r|%{"$($_.Name) ($($_.PrinterStatus), $($_.JobCount) jobs)"}) -join ', ')}
"starts with Windows: "+(((Get-CimInstance Win32_StartupCommand).Name|sort -u|select -First 20) -join ', ')
if(Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired'){'reboot pending'}
"top RAM: "+((Get-Process|group Name|%{[pscustomobject]@{n=$_.Name;m=($_.Group|measure WorkingSet64 -Sum).Sum}}|sort m -desc|select -First 6|%{"$($_.n) $([int]($_.m/1MB))MB"}) -join ', ')
"errors, 48 h (count source/id: newest message):"
Get-WinEvent -FilterHashtable @{LogName='System','Application';Level=1,2;StartTime=(Get-Date).AddHours(-48)} -MaxEvents 500|group ProviderName,Id|sort Count -desc|select -First 8|%{
 $m=($_.Group[0].Message -replace '\s+',' '); "$($_.Count)x $($_.Group[0].ProviderName -replace '^Microsoft-Windows-')/$($_.Group[0].Id): $($m.Substring(0,[Math]::Min(110,$m.Length)))"}
exit 0
