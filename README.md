# getNovel - download novel to txt
[![CI](https://github.com/z-Wind/get_novel/actions/workflows/ci.yml/badge.svg)](https://github.com/z-Wind/get_novel/actions/workflows/ci.yml)

## Table of Contents

* [Installation](#installation)
* [Examples](#examples)
* [Support](#support)

## Installation

需要先安裝 [Google Chrome](https://www.google.com/chrome/) 或 Chromium。

To build with two ways

    $ cd get_novel
    $ cargo build --release

(optional) To run unit tests:

    $ cd get_novel
    $ cargo test

(optional) To clean all except source code:

    $ cd get_novel
    $ cargo clean

## Examples

    $ cd get_novel/target/release
    $ ./get_novel -u url_novel_contents

先只下載前 3 章，確認內容是否正確：

    $ ./get_novel -u url_novel_contents --limit 3

* 程式會開啟 Chrome 視窗。遇到 Cloudflare 驗證時，在視窗中完成驗證後回到終端機按 Enter 重試，或輸入 `s` 跳過。
* 各章節存於執行檔旁的 `temp/<網站>/<作者_書名>/`，全部成功後合併為同層的 `<作者_書名>.txt`。
* 有章節下載失敗時會列出清單且不合併。重新執行同一指令，只會下載缺少的章節。
* 要重新下載已存在的章節，請先刪除對應的章節檔或整個資料夾。

## Support
- [小說狂人](https://czbooks.net/)
- [黃金屋](https://tw.hjwzw.com/)
- [稷下書院](https://www.novel543.com/)
- [飄天文學](https://www.piaotia.com/)
- [全本同人](https://www.qbtr.cc/)
- [UU看書](https://uukanshu.cc/)
