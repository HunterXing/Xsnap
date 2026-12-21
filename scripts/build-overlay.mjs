#!/usr/bin/env node
/**
 * 将截图覆盖层 TypeScript 源码转译为渲染进程可直接加载的 overlay.js。
 * 仅做类型擦除，不引入运行时依赖。
 */
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const sourcePath = path.join(root, 'src/renderer/overlay.ts')
const outputPath = path.join(root, 'src/renderer/overlay.js')

const source = fs.readFileSync(sourcePath, 'utf-8')
const result = ts.transpileModule(source, {
  compilerOptions: {
    target: ts.ScriptTarget.ES2020,
    module: ts.ModuleKind.None,
    removeComments: false,
    importHelpers: false,
    isolatedModules: true
  },
  fileName: sourcePath
})
if (result.diagnostics && result.diagnostics.length > 0) {
  for (const diagnostic of result.diagnostics) {
    console.error(ts.flattenDiagnosticMessageText(diagnostic.messageText, '\n'))
  }
  process.exit(1)
}
const banner = '/* 由 scripts/build-overlay.mjs 从 src/renderer/overlay.ts 生成，请勿直接编辑。 */\n'
fs.writeFileSync(outputPath, banner + result.outputText, 'utf-8')
console.log(
  `[xsnap] 已生成 ${path.relative(root, outputPath)} (${result.outputText.length} 字节)`
)
