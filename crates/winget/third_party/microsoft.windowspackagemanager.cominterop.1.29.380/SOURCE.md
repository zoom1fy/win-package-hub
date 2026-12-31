# Microsoft.WindowsPackageManager.ComInterop 1.29.380 (pinned)

These files are extracted verbatim from the NuGet package
`Microsoft.WindowsPackageManager.ComInterop` version `1.29.380`:

- Source: <https://api.nuget.org/v3-flatcontainer/microsoft.windowspackagemanager.cominterop/1.29.380/microsoft.windowspackagemanager.cominterop.1.29.380.nupkg>
- Package project: <https://github.com/microsoft/winget-cli>
- Package license: MIT (`<license type="expression">MIT</license>` in the nuspec)
- nupkg SHA-256: `09656D66CF4F5D101EA4ED3FEDB0733CA76FA224DFE6AD758BE247903E9DE696`

| File | Origin in package | SHA-256 |
|---|---|---|
| `Microsoft.Management.Deployment.winmd` | `lib/uap10.0/Microsoft.Management.Deployment.winmd` | `b101a7a50b4698af369a57ec4cfbcd2df934333e2b4b8fe4ba27968f3faf7d69` |
| `NOTICE.txt` | `NOTICE.txt` | `df2727a5905a6b80b79643f711969fc67643cd683a4280624786f3710663dba2` |
| `Microsoft.WindowsPackageManager.ComInterop.nuspec` | `Microsoft.WindowsPackageManager.ComInterop.nuspec` | `53c16f0b497e23d938827720a0ba4852862532ef190a6f376df8753591e6cf20` |

## Why only the WinMD is used

`windows-bindgen` 0.104.0 generates Rust bindings from the WinMD. At runtime the
`Microsoft.Management.Deployment.winmd` file must be deployed **next to the executable**
(see `apps/winget-poc/build.rs` and `docs/poc-winget.md`): it provides the Metadata-Based
Marshaling (MBM) metadata for the out-of-proc winget COM server. The native
`Microsoft.Management.Deployment.dll` factory from the same NuGet package is only needed
for registration-free activation through `DllGetActivationFactory`; `wingui-winget`
activates the classes directly with `CoCreateInstance(CLSID, CLSCTX_LOCAL_SERVER, IID)`
and does not ship that DLL.

## Regeneration

```powershell
pwsh scripts/gen-winget-bindings.ps1            # verifies the pinned hashes and regenerates bindings
pwsh scripts/gen-winget-bindings.ps1 -ForceDownload  # re-downloads the pinned nupkg first
```

If the WinMD is missing, the script downloads the pinned nupkg, checks its SHA-256 and
extracts the files above.
