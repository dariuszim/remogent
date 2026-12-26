# Working in a program window
# GUI helpers: text first, pictures last. Needs the logged-in user's session.
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Windows.Forms,System.Drawing
Add-Type 'using System;using System.Runtime.InteropServices;public static class W{
[DllImport("user32.dll")]public static extern bool SetForegroundWindow(IntPtr h);[DllImport("user32.dll")]public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")]public static extern bool ShowWindow(IntPtr h,int c);[DllImport("user32.dll")]public static extern bool IsIconic(IntPtr h);
[DllImport("user32.dll")]public static extern bool SetProcessDPIAware();[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")]public static extern void keybd_event(byte k,byte s,uint f,UIntPtr e);
[DllImport("user32.dll")]public static extern bool PrintWindow(IntPtr h,IntPtr d,uint f);
[DllImport("user32.dll")]public static extern void mouse_event(uint f,int x,int y,int d,UIntPtr e);}'
[void][W]::SetProcessDPIAware()
# Without this, classic Win32/WinForms controls show up as nameless panes. It fails when PowerShell is on the call stack, hence the thread.
Add-Type -ReferencedAssemblies UIAutomationClient,UIAutomationTypes 'using System.Threading;using System.Windows.Automation;public static class P{public static string E="";public static void Init(){
var t=new Thread(()=>{try{ClientSettings.RegisterClientSideProviderAssembly(System.Reflection.Assembly.Load("UIAutomationClientsideProviders, Version=4.0.0.0, Culture=neutral, PublicKeyToken=31bf3856ad364e35").GetName());}catch(System.Exception e){E=e.ToString();}});t.Start();t.Join();}}'
[P]::Init(); if([P]::E){"warning, classic controls unavailable: $([P]::E.Substring(0,200))"}
$Root=[Windows.Automation.AutomationElement]; $Tree=[Windows.Automation.TreeScope]; $All=[Windows.Automation.Condition]::TrueCondition
function tops { $Root::RootElement.FindAll($Tree::Children,$All)|? {$_.Current.Name} }
function wins { tops|%{"$($_.Current.Name)|$((Get-Process -Id $_.Current.ProcessId).Name)"} }
function win($t) { $w=tops|? {$_.Current.Name.IndexOf($t,[StringComparison]::OrdinalIgnoreCase) -ge 0}|select -First 1; if(!$w){throw "no window '$t'; see wins"}; $w }
function pat($e,$n) { $p=$null; if($e.TryGetCurrentPattern(("Windows.Automation.$n" -as [type])::Pattern,[ref]$p)){$p} }
function ui($t,$filter='',$max=60) {
 $n=0; foreach($e in (win $t).FindAll($Tree::Descendants,$All)) { $c=$e.Current
  if($c.IsOffscreen){continue}
  $k=$c.ControlType.ProgrammaticName -replace 'ControlType\.'; $v=pat $e ValuePattern; $g=pat $e TogglePattern
  $x=if($c.IsPassword){'***'}elseif($v){$v.Current.Value}elseif($g){$g.Current.ToggleState}else{''}; $x=("$x" -replace '\s+',' '); if($x.Length -gt 80){$x=$x.Substring(0,80)+'~'}
  if(!$c.Name -and !$x){continue}; $l="$k|$($c.Name)|$x".TrimEnd('|'); if($l.Length -gt 200){$l=$l.Substring(0,200)+'~'}
  if($l.IndexOf($filter,[StringComparison]::OrdinalIgnoreCase) -lt 0){continue}
  if(++$n -gt $max){"... more; use a filter: ui TITLE FILTER"; break}; if(!$c.IsEnabled){$l+=' (disabled)'}; $l } }
function find($t,$name) { $a=@((win $t).FindAll($Tree::Descendants,$All)|? {!$_.Current.IsOffscreen})
 $e=$a|? {$_.Current.Name -eq $name}|select -First 1
 if(!$e){$e=$a|? {$_.Current.Name.IndexOf($name,[StringComparison]::OrdinalIgnoreCase) -ge 0}|sort {$_.Current.ControlType.ProgrammaticName -eq 'ControlType.Text'}|select -First 1}; if(!$e){throw "no control '$name'; see ui"}; $e }
function front($t) { $h=[IntPtr](win $t).Current.NativeWindowHandle; if([W]::IsIconic($h)){[void][W]::ShowWindow($h,9)}
 # a tapped Alt key is what lets a background process change the foreground window
 [W]::keybd_event(18,0,0,[UIntPtr]::Zero); [void][W]::SetForegroundWindow($h); [W]::keybd_event(18,0,2,[UIntPtr]::Zero); sleep -m 300
 if([W]::GetForegroundWindow() -ne $h){throw "could not bring '$t' to the front"} }
function clickat($x,$y) { [void][W]::SetCursorPos($x,$y); [W]::mouse_event(2,0,0,0,[UIntPtr]::Zero); [W]::mouse_event(4,0,0,0,[UIntPtr]::Zero); sleep -m 300 }
function click($t,$name) { $e=find $t $name
 if($p=pat $e InvokePattern){$p.Invoke()}elseif($p=pat $e TogglePattern){$p.Toggle()}elseif($p=pat $e SelectionItemPattern){$p.Select()}elseif($p=pat $e ExpandCollapsePattern){$p.Expand()}
 else{front $t; $r=$e.Current.BoundingRectangle; clickat ([int]($r.X+$r.Width/2)) ([int]($r.Y+$r.Height/2))}; sleep -m 300 }
function put($t,$name,$text) { $p=pat (find $t $name) ValuePattern; if(!$p){throw "cannot set '$name'; use click and keys"}; $p.SetValue($text) }
function keys($t,$k) { front $t; [Windows.Forms.SendKeys]::SendWait($k); sleep -m 300 }
function shot($t,$path,$width=1000) { $w=win $t; $h=[IntPtr]$w.Current.NativeWindowHandle; if([W]::IsIconic($h)){[void][W]::ShowWindow($h,9); sleep -m 500}
 $r=$w.Current.BoundingRectangle; $b=New-Object Drawing.Bitmap ([int]$r.Width),([int]$r.Height); $g=[Drawing.Graphics]::FromImage($b)
 $d=$g.GetHdc(); [void][W]::PrintWindow($h,$d,2); $g.ReleaseHdc($d); $s=[Math]::Min(1,$width/$b.Width)
 $o=New-Object Drawing.Bitmap $b,([int]($b.Width*$s)),([int]($b.Height*$s)); $o.Save($path,[Drawing.Imaging.ImageFormat]::Jpeg)
 "$path $($o.Width)x$($o.Height), scale $([Math]::Round($s,2)), origin $([int]$r.X),$([int]$r.Y)" }
