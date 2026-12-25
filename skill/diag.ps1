# Compact read-only overview of a Windows computer.
$ErrorActionPreference='SilentlyContinue'
$o=Get-CimInstance Win32_OperatingSystem; $c=Get-CimInstance Win32_ComputerSystem; $p=Get-CimInstance Win32_Processor|select -First 1
"$($o.Caption) $($o.BuildNumber) | $($c.Model) | $($p.Name.Trim()) load $($p.LoadPercentage)% | up $([int]((Get-Date)-$o.LastBootUpTime).TotalHours)h | as $(whoami)"
"RAM free {0:n1}/{1:n1} GB" -f ($o.FreePhysicalMemory/1MB),($o.TotalVisibleMemorySize/1MB)
"disks: "+((Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3'|%{"{0} {1:n0}/{2:n0}GB free" -f $_.DeviceID,($_.FreeSpace/1GB),($_.Size/1GB)}) -join ', ')
$bad=Get-PhysicalDisk|? HealthStatus -ne 'Healthy'; if($bad){"UNHEALTHY: "+($bad.FriendlyName -join ', ')}
"net: "+((Get-NetIPConfiguration|? IPv4DefaultGateway|%{"$($_.InterfaceAlias) $($_.IPv4Address.IPAddress) gw $($_.IPv4DefaultGateway.NextHop)"}) -join ', ')
$d=Get-CimInstance Win32_PnPEntity -Filter 'ConfigManagerErrorCode<>0'; if($d){"device errors: "+(($d|select -First 8|%{"$($_.Name) ($($_.ConfigManagerErrorCode))"}) -join ', ')}
$s=Get-CimInstance Win32_Service -Filter "StartMode='Auto' and State<>'Running' and ExitCode<>0 and ExitCode<>1077"; if($s){"failed services: "+(($s|select -First 12|%{"$($_.Name) ($($_.ExitCode))"}) -join ', ')}
if(Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired'){'reboot pending'}
"top RAM: "+((Get-Process|group Name|%{[pscustomobject]@{n=$_.Name;m=($_.Group|measure WorkingSet64 -Sum).Sum}}|sort m -desc|select -First 6|%{"$($_.n) $([int]($_.m/1MB))MB"}) -join ', ')
"errors, 48 h (count source/id: newest message):"
Get-WinEvent -FilterHashtable @{LogName='System','Application';Level=1,2;StartTime=(Get-Date).AddHours(-48)} -MaxEvents 500|group ProviderName,Id|sort Count -desc|select -First 8|%{
 $m=($_.Group[0].Message -replace '\s+',' '); "$($_.Count)x $($_.Group[0].ProviderName -replace '^Microsoft-Windows-')/$($_.Group[0].Id): $($m.Substring(0,[Math]::Min(110,$m.Length)))"}
exit 0
