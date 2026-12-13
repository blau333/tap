$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

$babel = Join-Path $root "node_modules\.bin\babel.cmd"
$terser = Join-Path $root "node_modules\.bin\terser.cmd"

# Transpile the JSX app and update both the browser-loaded development bundle
# and the minified release bundle. Never leave the readable transpiled source
# in the public static directory.
$transpiled = Join-Path $env:TEMP "tap-app-$PID.js"
& $babel "client-src/tap-app.jsx" -o $transpiled | Out-Null
if ($LASTEXITCODE -ne 0) { throw "Babel failed to compile client-src/tap-app.jsx" }
& $terser $transpiled -c passes=2 -m -o "static/tap-app.js"
if ($LASTEXITCODE -ne 0) { throw "Terser failed to minify the app bundle" }
Copy-Item "static/tap-app.js" "static/tap-app.min.js" -Force
Remove-Item $transpiled -Force
if (Test-Path "static\tap-app.jsx") { Remove-Item "static\tap-app.jsx" -Force }
Copy-Item "button-animation.css" "static\button-animation.css" -Force
Copy-Item "chat-style.css" "static\chat-style.css" -Force
Copy-Item "client-src\e2ee.js" "static\e2ee.js" -Force
& $terser "client-src/e2ee.js" -c passes=2 -m -o "static/e2ee.min.js"
& $terser "client-src/webauthn.js" -c passes=2 -m -o "static/webauthn.min.js"

# Regenerate the vendored Blobatar renderer as a classic <script> (no ESM)
# from the installed blobatar package, so it stays in sync with node_modules.
$blobDist = Join-Path $root "node_modules\blobatar\dist\blob.js"
if (Test-Path $blobDist) {
  $blob = [System.IO.File]::ReadAllText($blobDist)
  $blob = ($blob -split "`r?`n" | Where-Object { -not $_.StartsWith("//# debugId=") -and -not $_.StartsWith("//# sourceMappingURL=") }) -join "`n"
  $blob = $blob.Replace("export{ar as blobatar,sr as layout};", "window.BLOBATAR=ar;window.BLOBATAR_BLOB_LAYOUT=sr;")
  $glue = @'

window.__blobatarUriCache = window.__blobatarUriCache || {};
function BlobImg(p) {
  var name = String(p && p.name != null ? p.name : "");
  var uri = window.__blobatarUriCache[name];
  if (!uri) {
    var svg = window.BLOBATAR(name, { background: "circle" });
    uri = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
    window.__blobatarUriCache[name] = uri;
  }
  return React.createElement("img", {
    src: uri,
    alt: "",
    draggable: false,
    className: "t-blob-img",
    style: {
      width: "100%",
      height: "100%",
      borderRadius: "50%",
      objectFit: "cover",
      display: "block"
    }
  });
}
window.BlobImg = BlobImg;
'@
  $out = $blob.TrimEnd() + $glue
  $enc = New-Object System.Text.UTF8Encoding($false)
  [System.IO.File]::WriteAllText((Join-Path $root "static\blobatar.js"), $out, $enc)
}

Write-Output "OK: minified app bundles and static/blobatar.js"