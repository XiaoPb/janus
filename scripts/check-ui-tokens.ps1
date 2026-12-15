param()

# Check runtime render code for direct numeric styling. Preferences,
# chart math, protocol constants, and named fixture palettes are not styling.
$ErrorActionPreference = 'Stop'
$src = Join-Path $PSScriptRoot '../crates/janus-ui/src'
$style = 'h|min_h|max_h|w|min_w|max_w|size|gap|gap_x|gap_y|p|p[xytrbl]|m|m[xytrbl]|rounded|top|left|right|bottom|text_size|border'
$literal = '\.(?:' + $style + ')\s*\(\s*px\(\s*-?\d+(?:\.\d*)?\s*\)'
$scale = '\.(?:gap(?:_[xy])?|p[xytrbl]?|m[xytrbl]?)_[1-9]\d*(?:p5)?\(\)|\.rounded_(?:sm|md|lg|full)\(\)'
$color = '\b(?:rgb|rgba)\s*\(\s*0x[a-fA-F0-9]{6,8}\s*\)'
$violations = @(
    Get-ChildItem -LiteralPath $src -File -Recurse -Filter '*.rs' | ForEach-Object {
        $file = $_
        $line = 0
        foreach ($content in [IO.File]::ReadLines($file.FullName)) {
            $line++
            if ($content -match '^\s*//') { continue }
            if ($content -match $literal -or $content -match $scale -or $content -match $color) {
                '{0}:{1}: {2}' -f $file.FullName, $line, $content.Trim()
            }
        }
    }
)
if ($violations.Count) {
    $violations | Write-Output
    throw 'Page styles must use design tokens or a named visual role.'
}
'Janus UI token check passed.'
