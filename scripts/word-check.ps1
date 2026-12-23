<#
.SYNOPSIS
    开发工具，不进产品：用 Word COM 读取探针 docx 的实际排版统计。

.DESCRIPTION
    S1.1-E 的测量手段。只读打开、不保存、不加入最近文件。

    用 CLSID 显式创建 Word（Word.Application 的 CLSID 是 000209FF-…，不是常见的
    00020905-…），避免 ProgID 被别的办公套件劫持；创建后校验 Application.Path 含
    "Microsoft Office"，否则直接失败。

    输出：
      - 控制台：ASCII 汇总表（文件名、页数、行数、段数、每段行数分布）
      - JSON：每段的行数、起始页、起始行号，以及页面设置与页脚域

    局限：DisplayAlerts = 0 会让 Word 静默走修复路径，
    因此"打开成功"不等于"文件无损坏"；该项由结构校验与人工打开共同保证。

.PARAMETER Dir
    探针 docx 所在目录。

.PARAMETER Json
    JSON 输出路径；留空则不写文件。

.NOTES
    不要在这里调 ExportAsFixedFormat 导出 PDF：S1.1 实测它会在后台 Word 里挂在一个
    不可见的模态对话框上永不返回。目视核对改为人工打开 docx。

    本文件必须带 UTF-8 BOM：PowerShell 5.1 没有 BOM 会按 ANSI 解码，中文注释与
    字符串会变成乱码。
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Dir,

    [string]$Json = ''
)

$ErrorActionPreference = 'Stop'

# WdStatistic
$wdStatisticLines = 1
$wdStatisticPages = 2
# WdInformation
$wdActiveEndPageNumber = 3
$wdFirstCharacterLineNumber = 10
$wdVerticalPositionRelativeToPage = 6
# WdBuiltinStyle
$wdStyleNormal = -1
# WdSaveOptions / WdFieldType
$wdDoNotSaveChanges = 0
$wdFieldPage = 33
# WdHeaderFooterIndex
$wdHeaderFooterPrimary = 1
$wdHeaderFooterEvenPages = 3

$clsid = [Type]::GetTypeFromCLSID([Guid]'000209FF-0000-0000-C000-000000000046')
$word = [Activator]::CreateInstance($clsid)
$results = @()

try {
    if ($word.Path -notmatch 'Microsoft Office') {
        throw "COM 对象不是 Microsoft Word：$($word.Path)"
    }
    $word.Visible = $false
    $word.DisplayAlerts = 0
    Write-Host "Word $($word.Version)  $($word.Path)"

    $files = Get-ChildItem -Path $Dir -Filter '*.docx' | Sort-Object Name
    if ($files.Count -eq 0) {
        throw "目录里没有 docx：$Dir"
    }

    foreach ($file in $files) {
        $entry = [ordered]@{ file = $file.Name }

        try {
            # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles
            $doc = $word.Documents.Open($file.FullName, $false, $true, $false)
        }
        catch {
            $entry['opened'] = $false
            $entry['error'] = $_.Exception.Message
            $results += [pscustomobject]$entry
            continue
        }

        try {
            $entry['opened'] = $true
            $section = $doc.Sections.Item(1)
            $page = $section.PageSetup

            $entry['pages'] = $doc.ComputeStatistics($wdStatisticPages)
            $entry['lines'] = $doc.ComputeStatistics($wdStatisticLines)
            $entry['paragraphs'] = $doc.Paragraphs.Count
            $entry['sections'] = $doc.Sections.Count

            # 页面设置（单位：磅）
            $entry['pageWidthPt'] = [math]::Round($page.PageWidth, 2)
            $entry['pageHeightPt'] = [math]::Round($page.PageHeight, 2)
            $entry['marginTopPt'] = [math]::Round($page.TopMargin, 2)
            $entry['marginBottomPt'] = [math]::Round($page.BottomMargin, 2)
            $entry['marginLeftPt'] = [math]::Round($page.LeftMargin, 2)
            $entry['marginRightPt'] = [math]::Round($page.RightMargin, 2)
            $entry['headerDistancePt'] = [math]::Round($page.HeaderDistance, 2)
            $entry['footerDistancePt'] = [math]::Round($page.FooterDistance, 2)
            # 这两个只在启用文档网格时才有意义；不启用时是 Word 的推算值，仅作记录
            $entry['linesPage'] = $page.LinesPage
            $entry['charsLine'] = $page.CharactersLine
            $entry['oddEvenHeaders'] = $page.OddAndEvenPagesHeaderFooter

            # 逐节页面设置与页脚（为 S1.9 多节附件文档验收准备）
            $sectionList = @()
            for ($si = 1; $si -le $doc.Sections.Count; $si++) {
                $sec = $doc.Sections.Item($si)
                $sp = $sec.PageSetup
                $sPrimary = $sec.Footers.Item($wdHeaderFooterPrimary)
                $secInfo = [ordered]@{
                    index = $si
                    marginTopPt = [math]::Round($sp.TopMargin, 2)
                    marginBottomPt = [math]::Round($sp.BottomMargin, 2)
                    marginLeftPt = [math]::Round($sp.LeftMargin, 2)
                    marginRightPt = [math]::Round($sp.RightMargin, 2)
                    footerDistancePt = [math]::Round($sp.FooterDistance, 2)
                    restartPageNumbering = $sPrimary.PageNumbers.RestartNumberingAtSection
                    startingNumber = $sPrimary.PageNumbers.StartingNumber
                    primaryFooterPageFields =
                        @($sPrimary.Range.Fields | Where-Object { $_.Type -eq $wdFieldPage }).Count
                }
                if ($sp.OddAndEvenPagesHeaderFooter) {
                    $sEven = $sec.Footers.Item($wdHeaderFooterEvenPages)
                    $secInfo['evenFooterPageFields'] =
                        @($sEven.Range.Fields | Where-Object { $_.Type -eq $wdFieldPage }).Count
                }
                $sectionList += [pscustomobject]$secInfo
            }
            $entry['sectionDetails'] = $sectionList

            # 页脚域：只读域类型与数量、对齐与缩进，不读正文
            # WdParagraphAlignment：0 = 左，1 = 居中，2 = 右，3 = 两端对齐
            $primary = $section.Footers.Item($wdHeaderFooterPrimary)
            $entry['primaryFooterFields'] = $primary.Range.Fields.Count
            $entry['primaryFooterPageFields'] =
                @($primary.Range.Fields | Where-Object { $_.Type -eq $wdFieldPage }).Count
            $entry['primaryFooterAlign'] = $primary.Range.ParagraphFormat.Alignment
            $entry['primaryFooterRightIndentPt'] =
                [math]::Round($primary.Range.ParagraphFormat.RightIndent, 2)
            $entry['primaryFooterLeftIndentPt'] =
                [math]::Round($primary.Range.ParagraphFormat.LeftIndent, 2)
            # 页脚文字相对页面顶边的纵向位置：用来核对页码落在版心下边缘之下多少
            $entry['primaryFooterTopPt'] =
                [math]::Round([double]$primary.Range.Information($wdVerticalPositionRelativeToPage), 2)
            if ($page.OddAndEvenPagesHeaderFooter) {
                $even = $section.Footers.Item($wdHeaderFooterEvenPages)
                $entry['evenFooterFields'] = $even.Range.Fields.Count
                $entry['evenFooterPageFields'] =
                    @($even.Range.Fields | Where-Object { $_.Type -eq $wdFieldPage }).Count
                $entry['evenFooterAlign'] = $even.Range.ParagraphFormat.Alignment
                $entry['evenFooterRightIndentPt'] =
                    [math]::Round($even.Range.ParagraphFormat.RightIndent, 2)
                $entry['evenFooterLeftIndentPt'] =
                    [math]::Round($even.Range.ParagraphFormat.LeftIndent, 2)
                $entry['evenFooterTopPt'] =
                    [math]::Round([double]$even.Range.Information($wdVerticalPositionRelativeToPage), 2)
            }

            # 逐段：行数、起始页、起始行号、相对页面的纵向位置
            $paraLines = New-Object System.Collections.Generic.List[int]
            $paraPages = New-Object System.Collections.Generic.List[int]
            $paraFirstLine = New-Object System.Collections.Generic.List[int]
            $paraTop = New-Object System.Collections.Generic.List[double]
            foreach ($p in $doc.Paragraphs) {
                $paraLines.Add([int]$p.Range.ComputeStatistics($wdStatisticLines))
                $paraPages.Add([int]$p.Range.Information($wdActiveEndPageNumber))
                $paraFirstLine.Add([int]$p.Range.Information($wdFirstCharacterLineNumber))
                $paraTop.Add([math]::Round([double]$p.Range.Information($wdVerticalPositionRelativeToPage), 2))
            }

            $entry['paraLines'] = ($paraLines -join ',')
            $entry['paraPages'] = ($paraPages -join ',')
            $entry['paraFirstLine'] = ($paraFirstLine -join ',')
            $entry['paraTopPt'] = ($paraTop -join ',')
            $entry['parasOneLine'] = @($paraLines | Where-Object { $_ -eq 1 }).Count
            $entry['parasWrapped'] = @($paraLines | Where-Object { $_ -gt 1 }).Count

            # 首段实际生效的段落格式（确认 Word 套用的默认值）
            $first = $doc.Paragraphs.Item(1)
            $fmt = $first.Format
            $entry['paraSpaceBeforePt'] = [math]::Round($fmt.SpaceBefore, 2)
            $entry['paraSpaceAfterPt'] = [math]::Round($fmt.SpaceAfter, 2)
            $entry['paraLineSpacingPt'] = [math]::Round($fmt.LineSpacing, 2)
            $entry['paraLineSpacingRule'] = $fmt.LineSpacingRule
            $entry['paraLeftIndentPt'] = [math]::Round($fmt.LeftIndent, 2)
            $entry['paraFirstLineIndentPt'] = [math]::Round($fmt.FirstLineIndent, 2)
            $entry['fontSizePt'] = $first.Range.Font.Size

            # Normal 样式自身带的段落格式
            $normal = $doc.Styles.Item($wdStyleNormal).ParagraphFormat
            $entry['normalSpaceAfterPt'] = [math]::Round($normal.SpaceAfter, 2)
            $entry['normalLineSpacingPt'] = [math]::Round($normal.LineSpacing, 2)
            $entry['normalLineSpacingRule'] = $normal.LineSpacingRule

            # 每页段数（段数即行数，前提是每段一行）
            $perPage = @()
            foreach ($n in ($paraPages | Select-Object -Unique)) {
                $perPage += "p${n}:$(@($paraPages | Where-Object { $_ -eq $n }).Count)"
            }
            $entry['parasPerPage'] = ($perPage -join ' ')
        }
        finally {
            $doc.Close($wdDoNotSaveChanges)
        }

        $results += [pscustomobject]$entry
    }
}
finally {
    $word.Quit()
    [System.Runtime.InteropServices.Marshal]::ReleaseComObject($word) | Out-Null
}

# ASCII 汇总表
Write-Host ''
Write-Host ('{0,-22} {1,6} {2,6} {3,6} {4,8} {5,8} {6,10} {7}' -f `
        'file', 'pages', 'lines', 'paras', 'oneLine', 'wrapped', 'linesPage', 'parasPerPage')
foreach ($r in $results) {
    if (-not $r.opened) {
        Write-Host ('{0,-22} OPEN FAILED: {1}' -f $r.file, $r.error)
        continue
    }
    Write-Host ('{0,-22} {1,6} {2,6} {3,6} {4,8} {5,8} {6,10} {7}' -f `
            $r.file, $r.pages, $r.lines, $r.paragraphs, $r.parasOneLine, $r.parasWrapped, `
            $r.linesPage, $r.parasPerPage)
}

Write-Host ''
Write-Host ('{0,-22} {1,9} {2,9} {3,11} {4,6} {5,8} {6,12}' -f `
        'file', 'beforePt', 'afterPt', 'lineSpcPt', 'rule', 'fontPt', 'normalAfterPt')
foreach ($r in $results) {
    if (-not $r.opened) { continue }
    Write-Host ('{0,-22} {1,9} {2,9} {3,11} {4,6} {5,8} {6,12}' -f `
            $r.file, $r.paraSpaceBeforePt, $r.paraSpaceAfterPt, $r.paraLineSpacingPt, `
            $r.paraLineSpacingRule, $r.fontSizePt, $r.normalSpaceAfterPt)
}

Write-Host ''
Write-Host ('{0,-22} {1,9} {2,11} {3,10} {4,10} {5,11} {6,10}' -f `
        'file', 'oddAlign', 'oddRightPt', 'oddLeftPt', 'evenAlign', 'evenRightPt', 'evenLeftPt')
foreach ($r in $results) {
    if (-not $r.opened) { continue }
    Write-Host ('{0,-22} {1,9} {2,11} {3,10} {4,10} {5,11} {6,10}' -f `
            $r.file, $r.primaryFooterAlign, $r.primaryFooterRightIndentPt, `
            $r.primaryFooterLeftIndentPt, $r.evenFooterAlign, `
            $r.evenFooterRightIndentPt, $r.evenFooterLeftIndentPt)
}

if ($Json -ne '') {
    $jsonText = $results | ConvertTo-Json -Depth 5
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $resolvedJson = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Json)
    [System.IO.File]::WriteAllText($resolvedJson, $jsonText, $utf8NoBom)
    Write-Host ''
    Write-Host "JSON: $Json"
}
