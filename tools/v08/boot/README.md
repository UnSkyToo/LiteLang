# BOOT · Windows x64 外部复核

日常离线重建见 [bootstrap](../../../bootstrap/README.md)。以下命令从仓库根运行，使用 PowerShell 7.2+。Python 3.11+ 仅用于外部检查、归档及开发同步。使用新运行号，保留失败目录。正式阶段需 G 调度、核准的 S 和独立 V。这里的命令不批准发布、清理或系统切换。

## 恢复和开发验证

单独复核解包后的 LiteLang 验证命令时，先核对开发包、独立登记的 SHA256SUMS 文件摘要及相应阶段记录。每个模式使用新目录。Guard 验输入拒绝及停止位置，Lexer 运行扫描器变体，Full 从缺表副本两轮重建，Repro 对照既有源文件的全部目标。资源密集的命令分时执行。所有锁和证据目录仅限副本。Before 仅用于回放候选 03 的准备器摘要错误。

~~~powershell
& ./tools/v08/boot/verify-cli.ps1 -Kit $unpacked -Inventory $approvedSums -Destination $fresh -Mode Full
~~~

用 G 的 [公开基线工具](../baseline.py) 在新的 $recovery 恢复目录校验标签、树、三个 ZIP、旧锁和发行记录。有已核准的同版恢复目录可以直接复用。原件仅供读取。baseline.ps1 串行重建旧六入口并与正式包逐字节比较。若不满足 3 GiB 可用提交内存，至多等待十分钟再中止。旧版结果独立存档。

~~~powershell
python -I -B tools/v08/baseline.py --restore $recovery
& ./tools/v08/boot/baseline.ps1 -Kit "$recovery/C0" -Destination "$work/baseline"
python -I tools/embed_std.py --check
$f = & ./tools/v08/boot/freeze.ps1 -Runtime $lib -Destination "$work/prepare"
& ./bootstrap/rebuild.ps1 -Stage C1 -Kit $oldKit -Runtime $f.Runtime -Source $f.Source -Manifest $f.Manifest -ManifestHash $f.ManifestHash -Destination "$work/prepare/C1" -PrepareOnly -Audit
~~~

$lib 指向与同一份 runtime 源码对应的 runtime.txt 和四份归档目录。$oldKit 使用 v0.7.0 原始开发 ZIP。准备阶段以原文重新生成标准库，退出状态 prepared 不能授权下一代。独立复核记录后将其摘要放入 $preparedSha，再检查拒绝原因、旧样例及可携带的源码集合。

~~~powershell
& ./tools/v08/boot/controls.ps1 -Recovery $recovery -Prepared "$work/prepare/C1" -PreparedHash $preparedSha -Destination "$work/controls"
python -I -B tools/v08/boot/test.py "$work/prepare" $f.ManifestHash $preparedSha "$work/projection"
~~~

## 预演、封包和回退

测试与策略跟随交付清单。public.ps1 只按 selfhost/lite.test.toml 的显式注册取源码。固定语料位于注册用例及 std/generator.lite。pack.py 独立解析注册、核验三份配置、运行库源码和工具许可。S 的 copies 记录 SDK 根说明和五个历史示例的字节来源。清单、生成表和知识索引另验。六目标只读取产品清单和源码，测试、策略、私有判据和工作目录均不进入其编译读集。

若只有已审计的开发链，使用以下命令在新目录生成兼容预检包。$pilot 指含 input、input.json、C1、C2 的开发目录。三个摘要依次为开发输入、C1 记录和 C2 记录。原始编译器、标准库、SDK 和运行库取自开发链，新加入的公开附件与启动脚本变化见 report.json。preflight-only.zip 禁止作为安装、预演或发布凭据。

~~~powershell
python -I -B tools/v08/boot/preflight.py $pilot $inputSha $c1Sha $c2Sha "$work/compatibility"
~~~

完整预演和正式封包在独立解包目录复查 test --list、fmt --check、lint、arch --check 和 quality --compare。测试列表要覆盖注册模块，Lint 要报告已检查测试输入。格式或规则发现与工具受阻分开记录。quality 以原件对照自身，须报告静态范围和仍未验证的运行证据。测试列举的日志留在独立工作目录。运行全部测试仍需另行验证。

freeze.ps1 只复制列明的工程、标准库、启动文件、运行库来源与公开附件。预演与正式链使用分开的新目录，内容同一。每个链目录含 S、input.json、runtime、C1、C2、C3。逐轮复核程序、锁、日志、审计版本和实际读集，再接受父代凭据。运行 -Audit 时从仓库调用 bootstrap/rebuild.ps1，并独立固定 [VA](../va/audit.ps1) 和验证侧脚本。标准库或目标运行库改变必须从 C0 重来。Variant 和 Next 仅支持兼容同一套标准库和运行库的源码变化。

~~~powershell
$f = & ./tools/v08/boot/freeze.ps1 -Runtime $lib -Destination $chain
$cfg = @{Source=$f.Source; Manifest=$f.Manifest; ManifestHash=$approvedSourceHash; Audit=$true}
$c1 = & ./bootstrap/rebuild.ps1 @cfg -Stage C1 -Kit $oldKit -Runtime $f.Runtime -Destination "$chain/C1"
$c2 = & ./bootstrap/rebuild.ps1 @cfg -Stage C2 -Parent $c1.record -ParentHash $c1.sha256 -Destination "$chain/C2"
$c3 = & ./bootstrap/rebuild.ps1 @cfg -Stage C3 -Parent $c2.record -ParentHash $c2.sha256 -Destination "$chain/C3" -Reverse -Jobs 2
~~~

预演的核准 JSON 需要 source、verdict 和 records 三项。前两项为 S、V 的 SHA-256，records 以 C1、C2、C3 为键，对应每代 record.json 的 SHA-256。独立核验后，使用 preview.py 生成 M6 开发包并在单独根目录复查知识索引。正式核准 JSON 需延用相同的 source 和 verdict，采用正式链的 records，再从预演 result.json 复制 installation、knowledge 和 developer 即工具摘要表、知识索引摘要、开发 ZIP 摘要。所有输入均需外部核准，不能只根据现场文件自签。

~~~powershell
python -I -B tools/v08/boot/preview.py $pilot $pilotReview $pilotReviewSha "$work/preview"
python -I -B tools/v08/boot/compare.py $chain $review $reviewSha "$work/compare"
python -I -B tools/v08/boot/pack.py $chain $review $reviewSha "$work/packages"
& ./tools/v08/boot/transition.ps1 -OldKit $oldKit -Kit "$work/packages/C2/lite-0.8.0-windows-x64.zip" -KitHash $approvedDeveloperHash -Parent $c2.record -ParentHash $c2.sha256 -ManifestHash $approvedSourceHash -Destination "$work/transition"
~~~

compare.py 核对阶段身份、审计附件、完整工具目录和各产物，保留 map 双方原始摘要，PDB 配对另验。pack.py 用各代完整入口导出并复读索引，重建四个样例，复查两套 ZIP 和中文空格路径。transition.ps1 仅在新目录中安装、解包复建、测试一次兼容帮助文本变体，再演练旧工程锁保护和整包往返。日志、历史失败和本机路径只在受控目录留存。独立运行记录及归档恢复见 [V 的核验边界](../verify/README.md)。
