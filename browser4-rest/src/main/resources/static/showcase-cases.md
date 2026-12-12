# Browser4 Showcase Cases

> Auto-generated from `showcase-cases.json`

## 目录

- 🌐 [浏览网页与获取信息](#web) — 7 examples
- ✍️ [填写表单与页面交互](#form) — 8 examples
- 📊 [从页面提取结构化数据](#extract) — 8 examples
- 🛒 [电商调研 · 采集 · 运营](#ecommerce) — 9 examples
- 📸 [截图、导出与视觉信息](#visual) — 6 examples
- ⚖️ [多页面横向对比](#compare) — 6 examples
- 💾 [保存文件与本地数据](#file) — 7 examples
- 🐝 [一台不够就多开几台](#swarm) — 7 examples
- 🤖 [自主完成任务](#agent) — 6 examples
- 🔧 [进阶玩法 · 开发与排错](#advanced) — 7 examples
- 🗄️ [把页面当成表格来查](#sql) — 6 examples
- 🕷️ [定时巡检 · 批量抓取](#crawl) — 6 examples
- 🖥️ [需要精细控制时的进阶用法](#cli) — 5 examples
- 🌐 [不同场景用不同浏览器](#multibrowser) — 8 examples
- 🎛️ [按页面实际版式定位内容](#powercss) — 7 examples
- 🎬 [视频网站实操](#video) — 6 examples
- 💻 [开发日常辅助](#coding) — 8 examples

---

## 🌐 浏览网页与获取信息

*Browsing the web and gathering information*

让代理像人一样打开网页、读内容、挑出重点，再把结果整理给你。

*Have the agent open pages, read them, and pull out the key points like a person would.*

共 **7** 个案例

### 1. 📰 新闻首页快速摘要

*Quick look at a news homepage*

- **难度**: 🟢 Easy
- **技术栈**: 打开网页 + 读取内容 / open page + read content

**描述**: 打开新闻站首页，自动整理出排名靠前的几条标题和要点。

*Open a news homepage and pull out the top headlines and highlights automatically.*

**Prompt**:

```
打开 https://news.ycombinator.com
看看首页排在前 5 条的新闻
把每条的标题、作者和分数整理出来
用 Markdown 表格发给我
```

*English prompt*

```
Open https://news.ycombinator.com
Look at the top 5 stories on the homepage
Give me each story's title, author, and score
Present it as a Markdown table
```

---

### 2. 🔍 用搜索引擎查资料

*Look things up on a search engine*

- **难度**: 🟢 Easy
- **技术栈**: 输入关键词 + 收集结果 / type a query + collect results

**描述**: 把问题交给搜索引擎，再把前几条结果的标题、摘要和链接带回来。

*Send a question to a search engine and bring back the titles, summaries, and links of the top results.*

**Prompt**:

```
打开 https://www.bing.com
搜索「Browser4 自动化」
把前 3 条结果的标题、摘要和链接告诉我
```

*English prompt*

```
Open https://www.bing.com
Search for "Browser4 automation"
Tell me the title, summary, and link of the top 3 results
```

---

### 3. 🦆 几个搜索站一起查

*Search several sites at once*

- **难度**: 🟡 Medium
- **技术栈**: 多窗口搜索 + 结果比对 / search in two places + compare results

**描述**: 在多个搜索引擎分别查同一个话题，汇总去重，看不同来源的说法差在哪。

*Search the same topic on more than one engine, merge and dedupe, and see how the coverage differs.*

**Prompt**:

```
分别打开 DuckDuckGo 和 Bing
两边都搜「AI agent browser automation」
记下两个网站各自前 5 条结果来自哪些网站
告诉我哪些网站两边都出现了
```

*English prompt*

```
Open DuckDuckGo and Bing separately
Search for "AI agent browser automation" on both
List the sites behind the top 5 results on each one
Tell me which sites show up on both
```

---

### 4. 🧩 留意页面上的小细节

*Notice the small details*

- **难度**: 🟢 Easy
- **技术栈**: 等待加载 + 读取细节 / wait for load + read details

**描述**: 等页面完全加载后，读出输入框的提示文字、图片说明、按钮标签这些普通采集看不到的细节。

*Wait for the page to finish loading, then read the hint text, image descriptions, and button labels that plain scraping misses.*

**Prompt**:

```
打开 https://gitee.com 首页
等页面完全加载
把搜索框里灰色的提示文字原样告诉我
再说一下网站图标的说明文字
最后告诉我顶部导航栏第一个按钮原本的说明文字
```

*English prompt*

```
Open the https://gitee.com homepage
Wait until the page has fully loaded
Tell me exactly what the gray hint text in the search box says
Then tell me what the site logo's description text says
Finally, what does the label on the first button in the top navigation say?
```

---

### 5. 📚 长文档通读并做摘要

*Read a long doc and summarize*

- **难度**: 🟡 Medium
- **技术栈**: 翻页阅读 + 整理标题 / scroll and read + organize headings

**描述**: 打开很长的技术文档，从头翻到底，整理各级标题并为每段写一句摘要。

*Open a long technical doc, scroll from top to bottom, and organize the headings with a short summary for each.*

**Prompt**:

```
打开 https://developer.mozilla.org/en-US/docs/Web/API/Document
一直翻到页面最底部
把所有二级、三级标题列出来
每个二级标题写一句摘要
最后数一下页面上有多少段示例代码
```

*English prompt*

```
Open https://developer.mozilla.org/en-US/docs/Web/API/Document
Scroll all the way to the bottom
List every second- and third-level heading
Write a one-sentence summary for each second-level heading
Finally count how many code samples are on the page
```

---

### 6. 📑 一次管好多个标签页

*Manage several tabs at once*

- **难度**: 🟢 Easy
- **技术栈**: 开标签页 + 切换 + 关闭 / open tabs + switch + close

**描述**: 同时开好几个标签页，查看、切换、关掉指定的那个，其他都不受影响。

*Open several tabs, check them, switch to one, and close it without disturbing the rest.*

**Prompt**:

```
打开 https://news.ycombinator.com
再新开两个标签页，分别打开 https://gitee.com/platon.AI/Browser4 和 https://baike.baidu.com
列出全部标签页，确认一共 3 个
切到第二个标签页，确认地址是 Browser4 仓库
把它关掉，再确认只剩 2 个
```

*English prompt*

```
Open https://news.ycombinator.com
Open two more tabs for https://gitee.com/platon.AI/Browser4 and https://baike.baidu.com
List all the tabs and confirm there are 3
Switch to the second tab and confirm the address is the Browser4 repo
Close it and confirm only 2 are left
```

---

### 7. 🔄 前进、后退与刷新

*Step back, forward, and refresh*

- **难度**: 🟡 Medium
- **技术栈**: 前进后退 + 刷新页面 / step back and forth + refresh

**描述**: 像平时用浏览器那样向前向后翻历史，再刷新页面确认内容。

*Move through page history the way you would by hand, then refresh to confirm what you see.*

**Prompt**:

```
打开 https://news.ycombinator.com
点进第一条新闻的链接
再点进那个页面上的第一个外部链接（如果有的话）
然后连续后退两次，每次告诉我现在在哪个网址
再前进一次，告诉我到了哪个页面
最后刷新当前页，确认还是 HN 首页
```

*English prompt*

```
Open https://news.ycombinator.com
Click into the first story link
Then click the first outside link on that page, if there is one
Step back twice, and tell me the address each time
Step forward once and tell me which page I'm on
Finally refresh and confirm it's still the HN homepage
```

---

## ✍️ 填写表单与页面交互

*Filling out forms and working with pages*

点按钮、打字、选下拉项、拖动滑块——你在浏览器里手动能做的，代理都能替你做。

*Clicking, typing, picking from a dropdown, sliding a handle — anything you would do by hand in a browser, the agent can do for you.*

共 **8** 个案例

### 1. 📝 填搜索框并按回车

*Fill in a search box*

- **难度**: 🟢 Easy
- **技术栈**: 输入关键词 + 提交搜索 / type a keyword + submit

**描述**: 在页面的搜索框里输入关键词，提交后等结果出来。

*Type a keyword into the page's search box, submit it, and wait for the results.*

**Prompt**:

```
打开 https://baike.baidu.com
在搜索框里输入「Browser4」
按回车，然后告诉我第一页有多少条结果
```

*English prompt*

```
Open https://baike.baidu.com
Type "Browser4" into the search box
Press Enter and tell me how many results the first page has
```

---

### 2. 📮 登录商城并挑选商品

*Log in to a shop and add items*

- **难度**: 🟡 Medium
- **技术栈**: 登录 + 挑选商品 + 查看购物车 / log in + add items + check the cart

**描述**: 用一个测试账号登录示例商城，挑两件商品放进购物车，再核对里面有什么。

*Sign in to a demo store with a test account, add two items to the cart, and check what's inside.*

**Prompt**:

```
打开 SauceDemo 测试商城
用账号 standard_user、密码 secret_sauce 登录
挑两件商品加入购物车
打开购物车看看
告诉我里面有几件商品，每件的名称和价格
不用真的走到付款那一步
```

*English prompt*

```
Open the SauceDemo demo store
Log in with the username standard_user and the password secret_sauce
Add two items to the cart
Open the cart
Tell me how many items are in it, with the name and price of each
No need to go all the way to payment
```

---

### 3. 🔐 登录带隐藏校验口令的网站

*Log in to a site with a hidden check code*

- **难度**: 🟡 Medium
- **技术栈**: 读取口令 + 登录 + 保持登录 / read the check code + log in + stay logged in

**描述**: 登录页里藏着一个校验口令，代理会先把它读出来再登录，然后用同一个登录状态继续取数据，最后登出。

*The login page carries a hidden check code; the agent reads it first, signs in, stays logged in to collect data, then logs out.*

**Prompt**:

```
打开 https://quotes.toscrape.com/login
这个登录页里藏着一个校验口令
先把它读出来，再用账号 test、密码 test 登录
登录后确认右上角从「登录」变成「登出」，侧边栏多出「Top Ten tags」
接着在登录状态下打开 https://quotes.toscrape.com/js/
取前 5 条名言的文字、作者和标签，用 JSON 返回
最后点登出，确认已经退出
全程保持同一个登录状态，不要中途更换
```

*English prompt*

```
Open https://quotes.toscrape.com/login
This login page hides a check code somewhere in it
Read that code first, then log in with the username test and the password test
Confirm the top corner changes from Log In to Log Out and a Top Ten tags sidebar appears
While still logged in, open https://quotes.toscrape.com/js/
Grab the text, author, and tags of the first 5 quotes and return them as JSON
Finally click Log Out and confirm you are signed out
Stay logged in the whole time - don't switch accounts
```

---

### 4. ☕ 在网上商店挑东西

*Browse and pick items in a shop*

- **难度**: 🟡 Medium
- **技术栈**: 搜索 + 加入购物车 / search + add to cart

**描述**: 搜商品、点进去、选好规格加进购物车，最后看看购物车里的东西。

*Search for a product, open it, pick the options, add it to the cart, and see what you ended up with.*

**Prompt**:

```
打开 https://demo.opencart.com
在搜索框里搜「phone」
点进第一个商品
如果有颜色可选，选一个
加入购物车，再打开购物车图标
告诉我购物车里有什么
```

*English prompt*

```
Open https://demo.opencart.com
Search the box for "phone"
Click into the first product
If there's a color to pick, choose one
Add it to the cart and open the cart
Tell me what's in there
```

---

### 5. ⌨️ 在编辑器里用键盘快捷键

*Use keyboard shortcuts in an editor*

- **难度**: 🟡 Medium
- **技术栈**: 输入文字 + 键盘快捷键 / type text + use shortcuts

**描述**: 像真的写一条 issue 那样，在网页编辑器里用快捷键加粗、变斜体、插入链接。

*Write in a web editor the way you really would, using shortcuts for bold, italic, and links.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4/issues/new
等页面加载完
在标题框输入「test: Browser4 快捷键测试」
把光标移到正文编辑区
依次按下加粗、斜体、插入链接的快捷键
最后告诉我编辑器里被选中的那段文字现在是什么样子
做完关掉标签页，不要真的创建 issue
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4/issues/new
Wait for the page to load
Type "test: Browser4 shortcut test" into the title field
Move the cursor into the body editor
Press the shortcuts for bold, italic, and insert link, one after another
Tell me what the selected text in the editor looks like now
Close the tab when done - do not actually create the issue
```

---

### 6. 🛝 拖动滑块调数值

*Move a slider to a value*

- **难度**: 🔴 Hard
- **技术栈**: 拖动滑块 + 读取数值 / move the handle + read the value

**描述**: 找到页面上的滑动条，按住滑块从左拖到右，再读出最后的数值。

*Find the slider on the page, hold the handle and slide it from left to right, then read the final number.*

**Prompt**:

```
打开 https://jqueryui.com/slider/
页面上有一个可以拖动的滑动条
按住滑块，从最左边一直拖到最右边
告诉我它现在的数值是多少（应该是 100）
```

*English prompt*

```
Open https://jqueryui.com/slider/
There's a slider you can move on the page
Hold the handle and slide it from the far left to the far right
Tell me the number it shows now (it should be 100)
```

---

### 7. 👁️ 鼠标停留看提示气泡

*Rest on a button to see its hint*

- **难度**: 🟡 Medium
- **技术栈**: 停留触发 + 读取提示 / rest the mouse + read the hint

**描述**: 把鼠标停在一个按钮上，等小提示气泡冒出来，读出上面的字。

*Hold the mouse over a button, wait for the little hint bubble, and read what it says.*

**Prompt**:

```
打开 https://getbootstrap.com/docs/5.0/components/tooltips/
往下滚到有提示气泡的那段示例
找到第一个带提示气泡的按钮或链接
把鼠标停在上面，等一会儿让它冒出来
告诉我气泡里写的是什么
再说一下按钮上原本设置的提示文字和气泡内容是否一致
```

*English prompt*

```
Open https://getbootstrap.com/docs/5.0/components/tooltips/
Scroll down to the example with the little hint bubbles
Find the first button or link that shows one
Rest the mouse on it and give it a moment to appear
Tell me what the bubble says
Then say whether the hint text stored on the button matches the bubble
```

---

### 8. ⭐ 给仓库点个星

*Give a repo a star*

- **难度**: 🟢 Easy
- **技术栈**: 打开页面 + 点击按钮 / open the page + click the button

**描述**: 打开项目主页，找到点赞按钮点一下，再看星数变了多少。

*Open the project page, click the star button, and see how the count changes.*

**Prompt**:

```
打开 https://github.com/platonai/Browser4
等页面完全加载
找到右上方的点星按钮（一般在 Fork 按钮旁边）
点一下给它点星
告诉我星数涨了多少
```

*English prompt*

```
Open https://github.com/platonai/Browser4
Wait for the page to fully load
Find the star button at the top right, next to Fork
Click it once to star the repo
Tell me how much the star count went up
```

---

## 📊 从页面提取结构化数据

*Extract structured data from pages*

把页面上的内容整理成规整的表格,按条件筛选出你要的字段。
页面改版了也不怕,照样能稳定拿到数据。
下面所有案例都在没有反爬的测试电商网站上跑,复制粘贴就能用。

*Turn what's on a page into a tidy table and filter it by the fields you need.
Even when the page gets redesigned, you still get the data reliably.
Every example below runs on bot-free test e-commerce sites, ready to copy-paste.*

共 **8** 个案例

### 1. 📘 一次抓出商品列表

*Grab a full product list in one go*

- **难度**: 🟢 Easy
- **技术栈**: 打开页面 + 抓取商品列表 + 导出文件 / Open page + pull product list + export file

**描述**: 这是个纯静态的电商练习站。先把页面完整存下来再分析,一次性拿到标题、价格、评分和封面。比一个个去抠元素更短,也更好复用。

*A plain static e-commerce practice site. Save the whole page first, then pull titles, prices, ratings, and cover images in one pass — shorter and easier to reuse than hand-picking each element.*

**Prompt**:

```
打开 https://books.toscrape.com/catalogue/page-1.html,这是 Books to Scrape 的商品列表页。
每本书都有标题、详情页链接、价格、评分和封面图。
把前 20 本书的这几项信息整理出来,要一个包含标题、链接、价格、星级、封面地址的列表。
存成 books_page1.json。
最后告诉我价格最高的 3 本书和它们的评分。
```

*English prompt*

```
Open https://books.toscrape.com/catalogue/page-1.html — the Books to Scrape product list.
Each book has a title, a details link, a price, a rating, and a cover image.
Pull the first 20 books and give me a list with all five: title, link, price, stars, and cover image address.
Save it as books_page1.json.
Finally, tell me the 3 most expensive books and their star ratings.
```

---

### 2. 📗 按价格区间挑书

*Filter books by a price range*

- **难度**: 🟡 Medium
- **技术栈**: 按价格筛选 + 排序 + 挑出最贵最便宜 / Filter by price + sort + pick extremes

**描述**: 价格是像 £51.77 这样的文字。先去掉英镑符号再按数字比较,然后从高到低排,一次就把符合区间的书挑出来。

*Prices come as text like £51.77. Strip the pound sign, compare them as numbers, then sort high to low to pull just the books in a range.*

**Prompt**:

```
打开 https://books.toscrape.com/catalogue/page-1.html,这是 Books to Scrape 的商品列表页。
先列出所有书的标题和原始价格文字。
再挑出价格在 40 到 60 英镑之间的书,按价格从高到低排。
另外把全页最贵的 3 本和最便宜的 3 本分别找出来。
最后告诉我 40 到 60 英镑区间一共有多少本书。
```

*English prompt*

```
Open https://books.toscrape.com/catalogue/page-1.html — the Books to Scrape product list.
First list every book's title and raw price text.
Then pick the books priced between £40 and £60 and sort them from highest to lowest.
Also find the 3 most expensive and the 3 cheapest books on the page.
Tell me how many books fall in the £40–£60 range.
```

---

### 3. 🏷️ 数出品类数量和价格档

*Count categories and price bands*

- **难度**: 🟡 Medium
- **技术栈**: 数出品类数量 + 划分价格档 + 汇总成报告 / Count categories + bucket prices + build a report

**描述**: 这是个模拟的网上商店。侧边栏每个品类都标着商品数,商品卡上有价格。把每个品类的数量数出来,再按价格分成几档,一份报告就出来了。

*A mock online store. Each sidebar category shows an item count, and product cards show prices. Count items per category, split everything into price bands, and you get a full report.*

**Prompt**:

```
打开 https://scrapeme.live/shop/,这是一个模拟商店的首页。
侧边栏里每个品类名字后面带着商品数量,比如「Cricket (15)」。
商品卡上标着价格。
先帮我数出每个品类各有多少个商品入口。
再把所有商品按价格分成几档:20 以下、20 到 40、40 到 60、60 以上,看哪一档最多。
最后告诉我哪个品类商品最多、哪个价格档最密集。
```

*English prompt*

```
Open https://scrapeme.live/shop/ — the homepage of a mock store.
In the sidebar, each category name carries an item count, like "Cricket (15)".
Product cards show their price.
First count how many products each category has.
Then group all products into price bands — under 20, 20–40, 40–60, 60+ — and see which band is the fullest.
Finally tell me which category has the most items and which band is the densest.
```

---

### 4. 🎯 两种找商品的方法对比

*Compare two ways to find products*

- **难度**: 🟡 Medium
- **技术栈**: 按名字找 + 按版式找 + 对比结果 / Find by name + find by layout + compare

**描述**: 页面的样式名改版后容易变,但元素在屏幕上的大小和位置不会。分别按名字找和按实际版式找,看哪种更不容易失效。

*Page style names change when a site is redesigned, but an element's size and position on screen don't. Find products both ways and see which holds up better.*

**Prompt**:

```
打开 https://scrapeme.live/shop/,这是一个模拟商店的首页。
用两种方式各找一遍商品卡片:一种按元素的样式名找,一种按它在屏幕上的实际位置和大小来找。
两种各取前 16 条,对比一下:
- 数量是否一样多
- 按版式找的方式有没有漏掉或筛掉某些卡片
- 如果哪天网站改了元素的样式名,哪一种会先失效
```

*English prompt*

```
Open https://scrapeme.live/shop/ — the homepage of a mock store.
Find the product cards two ways: once by the element's style name, and once by its actual on-screen position and size.
Take the top 16 from each and compare:
- Are the counts the same?
- Did the layout-based method drop any cards?
- If the site ever renames its element styles, which method breaks first?
```

---

### 5. 📋 整理版本号和下载量

*Tidy up versions and download counts*

- **难度**: 🟡 Medium
- **技术栈**: 逐层整理版本 + 汇总下载量 + 排个先后 / Step through versions + add downloads + rank

**描述**: 从项目的版本发布页里,把每个版本的版本号、发布时间,以及该版本所有安装包的下载量汇总出来。

*From a project's release page, gather each version's number, publish date, and the total downloads across all its installer files.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4/releases,这是项目的版本发布页。
每个版本都有版本号和发布时间。
每个版本下面还挂着多个安装包,各自有下载次数。
把每个版本的版本号、发布时间,以及它所有安装包的下载量加起来整理成一张表。
取最近 5 个版本,按总下载量从高到低排,告诉我哪个版本下载最多。
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4/releases — the project's release page.
Each release has a version number and a publish date.
Each release also lists several installer files, each with its download count.
Put each release's version, publish date, and total downloads across its files into one table.
Take the latest 5 releases, sort by total downloads from high to low, and tell me which version was downloaded the most.
```

---

### 6. 🏗️ 复杂表格自动对齐导出

*Align and export complex tables*

- **难度**: 🔴 Hard
- **技术栈**: 整理复杂表格 + 对齐全列 + 导出文件 / Tidy complex tables + align columns + export

**描述**: 维基百科类的统计表格常有跨行跨列。自动把这些合并的格子摊开,导出成整齐的表格,不会串行错位。

*Wiki-style stats tables often merge cells across rows and columns. Unfold them automatically and export a clean table with no misaligned rows.*

**Prompt**:

```
打开 https://baike.baidu.com/item/财富世界500强,这是「财富世界500强」的词条页。
页面里前两张统计表格有跨行和跨列的合并单元格。
把这两张表分别整理出来:表头对齐、合并的格子自动摊开、空的地方补上,按列排整齐。
导出成 fortune500_1.csv 和 fortune500_2.csv 两个文件。
告诉我每张表各整理出多少行数据。
```

*English prompt*

```
Open https://baike.baidu.com/item/财富世界500强 — the "Fortune Global 500" entry.
The first two stats tables on the page have merged cells spanning rows and columns.
Lay out each of the two tables neatly: align the header, unfold the merged cells, fill the gaps, and keep columns straight.
Export them as fortune500_1.csv and fortune500_2.csv.
Tell me how many data rows each table produced.
```

---

### 7. ♿ 新闻页标题和链接清单

*A headline and link inventory*

- **难度**: 🟢 Easy
- **技术栈**: 打开网页 + 列出标题和链接 + 数一数 / Open page + list headings and links + count

**描述**: 打开一个真实新闻站,把页面上所有标题和链接列一份清单,统计一下标题和链接各有多少、分别是什么。

*Open a real news site and list every heading and link, then tally how many there are and what they say.*

**Prompt**:

```
打开 https://news.ycombinator.com,这是 Hacker News 的首页。
把页面上所有标题列一份清单,看看一共多少个标题、它们分几级。
再把前 10 个链接的文字列出来。
最后告诉我标题的总数、各级标题各有多少个,以及这 10 个链接的文字。
```

*English prompt*

```
Open https://news.ycombinator.com — the Hacker News homepage.
List every heading on the page, and tell me how many there are and how many levels they come in.
Then list the text of the first 10 links.
Finally tell me the total number of headings, how many at each level, and the text of those 10 links.
```

---

### 8. 🎯 读取内嵌小窗口里的内容

*Read content inside an embedded window*

- **难度**: 🔴 Hard
- **技术栈**: 识别内嵌窗口 + 读取里面内容 + 两边对比 / Spot embedded window + read its content + compare

**描述**: 在一个专门测试内嵌小窗口的页面上,先把页面里的内嵌小窗口找出来,再读里面的标题和链接,最后和主页面做个对比。

*On a page built to test embedded windows, first find the window inside it, read its heading and links, then compare with the main page.*

**Prompt**:

```
打开 https://the-internet.herokuapp.com/iframe,这是内嵌小窗口的测试页。
先看看页面里一共有几个内嵌的小窗口(应该能看到一个)。
进到那个小窗口里,读出里面的大标题文字,数一数有多少个链接。
再回到主页面,数一数主页面有多少个链接。
对比两边的链接数量,说说小窗口里的内容和主页面是什么关系。
```

*English prompt*

```
Open https://the-internet.herokuapp.com/iframe — a test page for embedded windows.
First see how many embedded windows the page has (there should be one).
Go into that window, read its big heading, and count the links inside.
Back on the main page, count how many links it has.
Compare the two counts and explain how the window's content relates to the main page.
```

---

## 🛒 电商调研 · 采集 · 运营

*E-commerce: research, collecting, and store ops*

以 Amazon 为例，从查关键词、盯竞品到批量收集商品和评论，一个助手就能跑完整条流程。

*Using Amazon as the example: from keyword research and competitor tracking to collecting products and reviews, one assistant handles the whole flow.*

共 **9** 个案例

### 1. 🔍 Amazon 搜索页批量收集商品

*Collect products from an Amazon search page*

- **难度**: 🟡 Medium
- **技术栈**: 打开网页 + 搜索收集 + 导出成表 / open page + collect results + export table

**描述**: 在 amazon.com 搜一个关键词，把结果页前 20 个商品的标题、现价、原价、评分、评论数、是否 Prime、是否广告位一次收集下来，导出 CSV。

*Search amazon.com for a keyword and collect the first 20 products on the results page — title, current price, list price, rating, review count, Prime badge, and whether it is an ad — then export to CSV.*

**Prompt**:

```
打开 https://www.amazon.com，在搜索框输入「wireless headphones」并搜索。
等搜索结果页完全加载，如果商品还没出来就往下滚动等它加载。
收集前 20 个商品的标题、现价、原价（划线价）、星级、评论数、是否有 Prime 标记、商品图片说明，以及是不是广告位。
整理成 CSV 文件 amazon_serp_headphones.csv，表头用 title,current_price,list_price,rating,reviews,prime,sponsored,image_alt。
最后给我看看前 5 条和后 5 条的数据样例。
```

*English prompt*

```
Open https://www.amazon.com, type "wireless headphones" into the search box and search.
Wait for the results page to finish loading; if the products are not there yet, scroll down and wait.
Collect the first 20 products: title, current price, list (struck-through) price, star rating, review count, whether it has a Prime badge, the product image caption, and whether it is an ad.
Save it as a CSV file amazon_serp_headphones.csv with the header title,current_price,list_price,rating,reviews,prime,sponsored,image_alt.
Finally show me the first 5 and last 5 rows as a sample.
```

---

### 2. 📦 Amazon 商品详情逐个深挖

*Dig into each Amazon product page*

- **难度**: 🔴 Hard
- **技术栈**: 多页收集 + 逐项提取 + 合并成表 / open pages + collect details + merge into table

**描述**: 从搜索结果点进前几个商品页，把品牌、型号、规格、产品描述、主图和细节图、还有第一条评论的标题和作者都收集下来。

*Open the first few product pages from the search results and collect brand, model, specs, description, main and gallery images, plus the title and author of the top review.*

**Prompt**:

```
打开 https://www.amazon.com/s?k=wireless+headphones，跳过广告位，点进排名靠前的 5 个商品详情页。
对每个详情页收集：商品编号（ASIN）、标题、品牌、价格、货币、评分、评论数、有没有货、分类（面包屑）、主图和所有缩略图地址、规格参数、商品链接、来源。
合并成一个 JSON 文件 products_headphones_deep.json。
最后告诉我哪个品牌的规格参数最多。
```

*English prompt*

```
Open https://www.amazon.com/s?k=wireless+headphones, skip the ads, and click into the first 5 product detail pages.
For each page collect: product ID (ASIN), title, brand, price, currency, rating, review count, availability, category (breadcrumbs), main image and all thumbnail URLs, specs, product link, and source.
Merge everything into one JSON file products_headphones_deep.json.
Finally tell me which brand has the most spec entries.
```

---

### 3. 🏆 Amazon 热销榜前 50 收集

*Collect the top 50 from Amazon Best Sellers*

- **难度**: 🔴 Hard
- **技术栈**: 翻页收集 + 去重合并 + 导出成表 / page through + dedupe + export table

**描述**: 打开 Amazon 热销榜里某个子分类，连续翻页收集前 50 名商品的排名、标题、价格、星级、评论数和链接，导出 JSON。

*Open a subcategory of Amazon Best Sellers, keep paging, and collect the top 50 products' rank, title, price, stars, review count, and link — export as JSON.*

**Prompt**:

```
打开 https://www.amazon.com/Best-Sellers/zgbs/，进入耳机（Headphones）子分类。
连续往后翻页，收集每个商品卡片的排名、标题、价格、评分、评论数和商品链接，凑够 50 条后合并去重。
存成 JSON 文件 best_sellers_headphones.json，每条包含 rank、title、price、rating、reviews、url。
最后告诉我前 10 名里有没有 Bose、Sony 或 Apple 的产品。
```

*English prompt*

```
Open https://www.amazon.com/Best-Sellers/zgbs/ and go into the Headphones subcategory.
Keep paging forward and collect each card's rank, title, price, rating, review count, and product link until you have 50 items, then merge and dedupe.
Save as best_sellers_headphones.json, each item with rank, title, price, rating, reviews, url.
Finally tell me whether Bose, Sony, or Apple products appear in the top 10.
```

---

### 4. 🌍 同一商品多国亚马逊比价

*Compare one product across Amazon stores*

- **难度**: 🔴 Hard
- **技术栈**: 多站点 + 关键词解析 ASIN + 落地页校验 + 多币种解析 / multi-site + keyword-based ASIN resolution + landing-page validation + multi-currency parsing

**描述**: 按商品名(比如 AirPods Pro)解析出当前在售的 ASIN,在 amazon.com / amazon.co.uk / amazon.de / amazon.co.jp 四个站采集价格、原价、Prime 状态、评论数和评分,用表格展示并列明解析到的 ASIN。

*Resolve a live ASIN from a product name (e.g. AirPods Pro), then collect price, list price, Prime status, review count and rating on amazon.com / amazon.co.uk / amazon.de / amazon.co.jp, formatted as a table that names the resolved ASIN.*

**Prompt**:

```
目标商品: AirPods Pro 第 2 代 (USB-C 版)。不要写死 ASIN —— ASIN 会下架、换版或改指向别的商品。

【1. 解析商品身份（每次运行都做）】
在 amazon.com 搜索 "AirPods Pro 2 USB-C"，取第一个标题含 "AirPods Pro" 的自然结果（跳过 sponsored 且品牌不符的卡片），记录它的 ASIN / 标题 / URL。
若搜索无结果或标题不匹配，按兜底候选列表逐个探测 /dp/<ASIN>（如 B0CHWRXH8B）：落地页标题出现 "Page Not Found"、"Looking for something?" 或标题不含 "AirPods Pro"，即判定该 ASIN 失效，换下一个候选。
把解析结果写进输出：resolved_asin 与解析来源 (serp / dp / fallback-candidates)。

【2. 采集】
用 resolved_asin 在 amazon.com、amazon.co.uk、amazon.de、amazon.co.jp 打开 /dp/<ASIN>，每个站采集：当前价（注意币种符号）、原价、Prime 状态、评论数、评分。
每个站都要校验落地页标题含 "AirPods Pro"；若该站没有这个 ASIN（Page Not Found、跳到别的商品、价格区为空），先用关键词 "AirPods Pro 2 USB-C" 在该站搜索并取首个匹配结果，仍无则把该站标为 not_listed。

【3. 输出】
对比表必须含 resolved_asin 和每站的 resolution(serp / dp / fallback / not_listed)；缺失值写 N/A，不得编造价格；最后说明哪个站最便宜、价差多大（跨币种比较时注明汇率来源）。
```

*English prompt*

```
Target product: AirPods Pro 2nd gen (USB-C). Do not hard-code an ASIN — ASINs get delisted, revised, or repointed to a different product.

[1. Resolve the product (on every run)]
Search amazon.com for "AirPods Pro 2 USB-C" and take the first organic result whose title contains "AirPods Pro" (skip sponsored cards from other brands); keep its ASIN / title / URL.
If the SERP is empty or nothing matches, probe /dp/<ASIN> for each fallback candidate (e.g. B0CHWRXH8B): a landing page titled "Page Not Found" / "Looking for something?", or one whose title lacks "AirPods Pro", invalidates that ASIN — move on to the next candidate.
Record resolved_asin and how it was resolved (serp / dp / fallback-candidates) in the output.

[2. Collect]
Open /dp/<resolved_asin> on amazon.com, amazon.co.uk, amazon.de, and amazon.co.jp; per site collect current price (local currency symbol), list price, Prime flag, review count, rating.
Verify every landing-page title contains "AirPods Pro"; if a marketplace does not carry that ASIN (Page Not Found, redirect to another product, empty price block), search that site for "AirPods Pro 2 USB-C" and use the first match; if there is still none, mark the site not_listed.

[3. Report]
The comparison table must include resolved_asin and each site's resolution (serp / dp / fallback / not_listed); write N/A for missing values and never invent a price. Finally state which marketplace is cheapest and the price spread (cite the FX source when converting currencies).
```

---

### 5. 📊 品类价格与品牌格局调研

*Survey a category's price and brand landscape*

- **难度**: 🔴 Hard
- **技术栈**: 翻页收集 + 分组统计 + 生成简报 / collect pages + group & count + write brief

**描述**: 搜一个品类关键词，统计前 60 个商品的价格区间、评论量、评分分布，找出头部品牌和还没被占满的价格区间。

*Search a category keyword and break down the top 60 products by price range, review volume, and rating, then flag the leading brands and the price ranges still open.*

**Prompt**:

```
在 amazon.com 搜索「running shoes men」，一直翻到第 3 页，把这几页商品一起收集（标题、品牌、现价、评分、评论数、是否广告位）。
整理成统计：
价格区间分 <$50、$50–$100、$100–$150、$150–$200、>$200；
评论量分 <100、100–1k、1k–10k、>10k；
评分分 <4.0、4.0–4.3、4.3–4.6、4.6–4.8、4.8–5.0。
再列出出现最多的前 5 个品牌。
最后给我一份竞品简报，回答：哪个价格区间最挤？评论数和评分是不是正相关？
```

*English prompt*

```
On amazon.com search "running shoes men", keep paging to page 3, and collect the products across those pages together (title, brand, current price, rating, reviews, whether it is an ad).
Then report: price ranges <$50, $50–$100, $100–$150, $150–$200, >$200; review counts <100, 100–1k, 1k–10k, >10k; ratings <4.0, 4.0–4.3, 4.3–4.6, 4.6–4.8, 4.8–5.0.
Also list the top 5 brands by how often they appear.
Finally give me a competitor brief and answer: which price range is most crowded? Are reviews and ratings positively correlated?
```

---

### 6. 🛒 模拟一次逛网店加购物车

*Walk through shopping: search to cart*

- **难度**: 🟡 Medium
- **技术栈**: 打开网页 + 按步操作 + 汇总结果 / open page + step through + report result

**描述**: 在 amazon.com 完整走一遍不登录的购物流程：搜索、进详情、选规格、加入购物车、看购物车、记下总价，但不会真的下单。

*Go through a guest shopping flow on amazon.com: search, open a detail page, pick options, add to cart, view the cart, and note the total — without ever placing an order.*

**Prompt**:

```
打开 https://www.amazon.com，搜「portable bluetooth speaker」，跳过广告位，点进第三个自然结果。
有规格可选就先选好，再加入购物车，然后打开购物车看看。
告诉我购物车里有几件、每件叫什么、各几件、小计多少。
整个过程不要登录，也别真的下单，做完关掉。
```

*English prompt*

```
Open https://www.amazon.com, search "portable bluetooth speaker", skip the ads, and click the third organic result.
If there are options, pick them, then add to cart and open the cart.
Tell me how many items are in the cart, each item's name and quantity, and the subtotal.
Do not log in and do not actually place an order; close up when done.
```

---

### 7. 💬 Amazon 商品评论批量收集

*Collect Amazon product reviews in bulk*

- **难度**: 🔴 Hard
- **技术栈**: 翻页收集 + 展开全文 + 汇总统计 / page through + expand text + summarise

**描述**: 从商品页进入评论区，连续翻页收集前 50 条评论：评分、标题、昵称、日期、正文、是否已验证购买、是否 Vine 评论。

*From a product page into its reviews, keep paging and collect the first 50: rating, title, nickname, date, body, Verified Purchase, and Vine flags.*

**Prompt**:

```
目标 ASIN: B0CHWRXH8B (AirPods Pro 2)。

先打开 https://www.amazon.com/dp/B0CHWRXH8B 校验标题含 "AirPods Pro"（若显示 Page Not Found，说明该 ASIN 已失效，改用 amazon.com 搜索 "AirPods Pro 2 USB-C" 取首个匹配结果的 ASIN），
然后从 https://www.amazon.com/product-reviews/<ASIN>/ 开始，
按 "Most recent" 排序，连续翻页抓取前 50 条评论（去重后），
每条采集：评分、标题、评论者昵称、日期、正文、Verified Purchase 标记、Vine 标记、helpful_count。
合并写入 reviews_AirPodsPro2.json。

最后输出：Vine 评论占比、Verified Purchase 占比、评分分布（4–5 星 vs 3 星及以下）、评分 4 星以下的评论标题列表。
```

*English prompt*

```
Target ASIN: B0CHWRXH8B (AirPods Pro 2).

First open https://www.amazon.com/dp/B0CHWRXH8B and verify the title contains "AirPods Pro" (a "Page Not Found" page means the ASIN is dead — search amazon.com for "AirPods Pro 2 USB-C" and use the first matching result's ASIN).
Then start from https://www.amazon.com/product-reviews/<ASIN>/, sort by "Most recent", paginate, and scrape the first 50 unique reviews.
Each review: rating, title, reviewer nickname, date, body, Verified Purchase flag, Vine flag, helpful_count.
Merge and dedupe, write reviews_AirPodsPro2.json.

Finally report: Vine review share, Verified Purchase share, rating distribution (4–5 stars vs 3 and below), and list titles of reviews below 4 stars.
```

---

### 8. ⏰ 多个商品定时盯价格变化

*Watch prices on several products over time*

- **难度**: 🔴 Hard
- **技术栈**: 定时查看 + 记录价格 + 变化提醒 / check hourly + log prices + alert changes

**描述**: 每隔一小时看一遍一组商品的价格，记下每次的现价、原价和 Prime 状态，价格一有变化就提醒你。

*Check a set of products' prices every hour, record current price, list price, and Prime status each time, and alert you whenever a price changes.*

**Prompt**:

```
每小时巡检以下 5 个 ASIN 在 amazon.com 的价格，巡检 24 次。

【ASIN 稳定性】巡检前先解析一次商品身份：在 amazon.com 搜索商品名，取首个标题匹配结果的 ASIN，并用 /dp/<ASIN> 校验标题。
若某个 ASIN 在某一轮返回 Page Not Found、跳到别的商品或标题不再匹配，标记为 expired，用商品名重新解析出替换 ASIN 后继续巡检，
并在 price_log.jsonl 追加 {"event":"asin_resolved","old_asin":..,"new_asin":..}；巡检不得中断，也不得把失效 ASIN 的空价格写进日志。

巡检清单：
  B0CHWRXH8B — AirPods Pro 2 (USB-C)
  B0HJBFTL8S — Apple AirPods 5
  B0CQKQ5374 — Sony WH-1000XM5
  B09YHN9LG  — Bose QuietComfort Ultra
  B08N5WRWNW — AirPods Max

每次巡检记录 current_price、list_price、Prime 状态，追加写入 price_log.jsonl。
若某 ASIN 价格变动，打印告警：[ALERT] <ASIN> price changed: old=$X → new=$Y。
24 次后汇总：描述价格变化趋势、列出哪些 ASIN 发生过变动及幅度。
```

*English prompt*

```
Poll the following 5 ASINs on amazon.com hourly, 24 runs in total.

[ASIN stability] Resolve each product identity once before the loop: search the product name on amazon.com, take the first title match's ASIN, and verify its /dp/<ASIN> title.
If an ASIN returns Page Not Found, redirects to another product, or no longer matches its title in any run, mark it expired, re-resolve it from the product name and keep watching,
appending {"event":"asin_resolved","old_asin":..,"new_asin":..} to price_log.jsonl; never abort the loop and never log a price for an expired ASIN.

Watchlist:
  B0CHWRXH8B — AirPods Pro 2 (USB-C)
  B0HJBFTL8S — Apple AirPods 5
  B0CQKQ5374 — Sony WH-1000XM5
  B09YHN9LG  — Bose QuietComfort Ultra
  B08N5WRWNW — AirPods Max

Each run record current_price, list_price, and Prime status, appending to price_log.jsonl.
Alert on any price change: [ALERT] <ASIN> price changed: old=$X → new=$Y.
After 24 runs, describe the price-change trend and list which ASINs moved and by how much.
```

---

### 9. 🛍️ 网店后台添加一个新商品

*Add a new product in a store admin*

- **难度**: 🟡 Medium
- **技术栈**: 登录后台 + 填写表单 + 核对结果 / log in + fill form + verify result

**描述**: 登录一个网店后台，进入商品目录，填好名称和价格，保存上架，再回到列表确认新商品已经出现。

*Log into a store admin, open the product catalog, fill in a name and price, save it, then check the listing to confirm the new product appears.*

**Prompt**:

```
目标网站：https://shopware6-demo.orbitvu.com（公开演示网店，后台能稳定登录）。
打开 https://shopware6-demo.orbitvu.com/admin，用账号 admin、密码 shopware 登录后台。
在左侧菜单找到「Catalogues → Products」，点进去打开商品列表，再点「Add product」新建。
填写必填项：名称写「Browser4 测试商品」，毛价填 19.99，税率保持默认。
点保存，等它存好，再回列表确认新商品出现（总数加 1，产品编号以 SW 开头）。
最后告诉我新商品的产品编号、系统自动算出的净价，以及现在列表里一共多少商品。
```

*English prompt*

```
Target site: https://shopware6-demo.orbitvu.com (an open demo store with stable admin login).
Open https://shopware6-demo.orbitvu.com/admin and log in with username admin / password shopware.
In the left menu find Catalogues → Products, open the product list, and click Add product.
Fill the required fields: Name = "Browser4 Test Product", gross price = 19.99, keep the default tax rate.
Click Save, wait for it to store, then go back to the list and confirm the new product appears (total goes up by 1, product number starts with SW).
Finally tell me the new product number, the net price the system calculated, and the total product count now.
```

---

## 📸 截图、导出与视觉信息

*Screenshots, exports, and visual details*

整页长截图、只截某个元素、把页面导出成 PDF——让结果看得见。

*A full-page shot, just one element, or the whole page as a PDF - make the result something you can see.*

共 **6** 个案例

### 1. 🖼️ 截一张完整长图

*Take one long full-page shot*

- **难度**: 🟢 Easy
- **技术栈**: 打开网页 + 整页截图 / open page + full-page shot

**描述**: 从上到下把整页截下来，存成一张长图。

*Capture the whole page from top to bottom as a single long image.*

**Prompt**:

```
打开 https://news.ycombinator.com
把整个首页完整截成一张长图
保存为 hn_home.png
```

*English prompt*

```
Open https://news.ycombinator.com
Capture the entire homepage as one long image
Save it as hn_home.png
```

---

### 2. 🎯 只截页面上的那张图

*Capture just one image on the page*

- **难度**: 🟢 Easy
- **技术栈**: 定位图片 + 单独截图 / find the image + capture it

**描述**: 只截右侧信息框里的主图，不要整个页面。

*Grab only the main image in the info box, not the whole page.*

**Prompt**:

```
打开 https://baike.baidu.com/item/浏览器
找到右侧信息框里的那张主图
只截这张图本身，保存为 wiki_browser_lead.png
最后告诉我它的宽和高各是多少像素
```

*English prompt*

```
Open https://baike.baidu.com/item/浏览器
Find the main image in the info box on the right
Capture just that image and save it as wiki_browser_lead.png
Then tell me its width and height in pixels
```

---

### 3. 📄 把长文档存成 PDF

*Save a long page as PDF*

- **难度**: 🟢 Easy
- **技术栈**: 打开网页 + 导出 PDF / open page + export PDF

**描述**: 把网页按原样打印成 PDF，排版和分页都保留下来。

*Print the page as a PDF exactly as it looks, keeping the layout and page breaks.*

**Prompt**:

```
打开 https://developer.mozilla.org/en-US/docs/Web/API/Element
一直滚到页面底部，等图片都加载出来
把整个页面导出成 PDF，保存为 mdn_element.pdf
用 A4 纸、竖版，页边距适中
```

*English prompt*

```
Open https://developer.mozilla.org/en-US/docs/Web/API/Element
Scroll to the bottom and let every image finish loading
Export the whole page as a PDF and save it as mdn_element.pdf
Use A4, portrait, with moderate margins
```

---

### 4. 🔍 标出重点再截图

*Mark the highlights, then capture*

- **难度**: 🟡 Medium
- **技术栈**: 标注重点 + 整页截图 / mark highlights + full-page shot

**描述**: 先给要找的内容加上醒目边框，再截图，一眼看出数据在哪。

*Put a bright border around the content you care about, then screenshot so you can see where the data sits.*

**Prompt**:

```
打开 https://news.ycombinator.com
给每条新闻标题所在的那一行加上黄色边框
再截一张整页长图，保存为 hn_highlighted.png
```

*English prompt*

```
Open https://news.ycombinator.com
Put a yellow border around every row that holds a story title
Then take one long full-page shot and save it as hn_highlighted.png
```

---

### 5. 🌈 提取网站的配色

*Pull the site's color palette*

- **难度**: 🟡 Medium
- **技术栈**: 读取颜色 + 整理配色 / read colors + build a palette

**描述**: 读出页面上真正显示出来的颜色，整理成一套配色，看出网站的主色调。

*Read the colors the page actually shows, turn them into a small palette, and name the site's dominant tone.*

**Prompt**:

```
打开 https://gitee.com
等页面完全加载，包括后面陆续加载出来的内容
看看页面背景、各级标题、链接和按钮分别是什么颜色
把这些颜色整理成 5 到 6 个色块组成的配色表
告诉我这个首页整体偏什么色系
```

*English prompt*

```
Open https://gitee.com
Wait until the page is fully loaded, including anything that loads a little later
Look at the page background, the headings, the links, and the buttons
Turn those colors into a palette of 5 to 6 swatches
Tell me which color family the homepage leans toward
```

---

### 6. 🔎 给链接画框再截图

*Box the links, then capture*

- **难度**: 🟢 Easy
- **技术栈**: 圈出链接 + 整页截图 / outline links + full-page shot

**描述**: 把含有某个词的链接全部圈出来，再截图留个记录。

*Outline every link that contains a word, then screenshot to keep a record.*

**Prompt**:

```
打开 https://news.ycombinator.com
找出页面上所有带「Comment」字样的链接
给它们加上 2 像素粗的红色实线边框
再截一张整页图，保存为 hn_comment_links.png
```

*English prompt*

```
Open https://news.ycombinator.com
Find every link on the page that contains the word "Comment"
Give each one a 2-pixel solid red border
Take a full-page shot and save it as hn_comment_links.png
```

---

## ⚖️ 多页面横向对比

*Compare pages side by side*

同时打开几个页面，把信息摆在一起比较，最后输出差异。

*Open a few pages at once, put their details next to each other, and report the differences.*

共 **6** 个案例

### 1. 🌟 两个仓库的热度对比

*Compare two repos' popularity*

- **难度**: 🟡 Medium
- **技术栈**: 开两个页面 + 对比数据 / open two pages + compare details

**描述**: 比较两个相关项目的最新版本和受欢迎程度。

*Check the latest release and how popular two related projects are.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4 和 https://gitee.com/mirrors/Puppeteer
对比两个仓库的最新版本号、发布时间和星数
用表格列出来
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4 and https://gitee.com/mirrors/Puppeteer
Compare the latest version number, release date, and star count of the two
Lay it out in a table
```

---

### 2. 🔤 同一关键词的结果对比

*Compare results for one keyword*

- **难度**: 🟡 Medium
- **技术栈**: 两次搜索 + 结果对比 / two searches + compare results

**描述**: 用同一个词在不同地方搜，看结果差在哪里。

*Search the same word in two places and see how the results differ.*

**Prompt**:

```
在 GitHub 上分别搜索「Browser4」和「Playwright」
对比两组结果里各前 3 名的星数和使用的语言
用表格列出来
```

*English prompt*

```
Search GitHub for "Browser4" and then for "Playwright"
Compare the star counts and main languages of the top 3 results in each
Lay it out in a table
```

---

### 3. 📊 比较网页打开速度

*See which page opens faster*

- **难度**: 🟡 Medium
- **技术栈**: 记录耗时 + 对比速度 / time the loads + compare speed

**描述**: 记下每个页面什么时候能开始操作、什么时候完全加载完，再比较谁更快。

*Note when each page becomes usable and when it finishes loading, then compare.*

**Prompt**:

```
分别打开 https://news.ycombinator.com 和 https://gitee.com/platon.AI/Browser4
记下每个页面开始能操作的时间、完全加载完的时间，以及一共请求了多少个文件
对比两个网站哪个打开更快
```

*English prompt*

```
Open https://news.ycombinator.com and https://gitee.com/platon.AI/Browser4 separately
For each, note when the page first becomes usable, when it finishes loading, and how many files it requested
Compare which site opens faster
```

---

### 4. 🌍 三个百科词条结构对比

*Compare three related entries*

- **难度**: 🔴 Hard
- **技术栈**: 多页阅读 + 结构对比 / read several pages + compare structure

**描述**: 打开三个相关的词条，比字数、标题数量、摘要长短和信息框内容。

*Open three related entries and compare their length, heading count, summary size, and info-box fields.*

**Prompt**:

```
打开 https://baike.baidu.com/item/网页爬虫
再打开 https://baike.baidu.com/item/浏览器自动化 和 https://baike.baidu.com/item/Playwright
对比这三个词条：总字数、二级标题数量、首段摘要长度，以及右侧信息框有多少项
用表格汇总差异，说说哪个词条写得最完整
```

*English prompt*

```
Open https://baike.baidu.com/item/网页爬虫
Then open https://baike.baidu.com/item/浏览器自动化 and https://baike.baidu.com/item/Playwright
Compare the three on total word count, number of second-level headings, length of the opening summary, and how many fields the info box on the right has
Summarize the differences in a table and say which entry feels the most complete
```

---

### 5. 📝 同一页面先后对照

*Compare one page with itself later*

- **难度**: 🟡 Medium
- **技术栈**: 两次存档 + 找出差异 / save twice + spot the changes

**描述**: 把同一个页面先后各存一份，自动标出新增、删除和改动的地方。

*Save the same page twice, a moment apart, and flag what was added, removed, or reworded.*

**Prompt**:

```
打开 https://news.ycombinator.com
先存一份页面存档，叫 s1
刷新页面后再存一份，叫 s2
把两份存档对照一下
告诉我哪些链接有了变化：新加的、删掉的、文字改过的
```

*English prompt*

```
Open https://news.ycombinator.com
Save a copy of the page and call it s1
Refresh the page and save another copy, called s2
Compare the two copies
Tell me which links changed - added, removed, or reworded
```

---

### 6. 🌐 用两种浏览器打开同一页

*Open the same page in two browsers*

- **难度**: 🔴 Hard
- **技术栈**: 换浏览器打开 + 对比显示 / switch browsers + compare display

**描述**: 同一个页面分别用 Chrome 和 Brave 打开，比较显示效果和浏览器的自我介绍。

*Open one page in Chrome and in Brave and compare how it looks and how the browser introduces itself.*

**Prompt**:

```
用 Chrome 打开 https://gitee.com/platon.AI/Browser4
记下页面标题、浏览器对自己的介绍，以及正文第一个二级标题的文字
再用 Brave 打开同一个地址，同样记下这三样
最后对比两者在浏览器介绍和第一屏显示上有没有不同
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4 in Chrome and note the page title, how the browser identifies itself, and the text of the first second-level heading in the body
Then open the same address in Brave and note the same three things
Finally compare whether the two differ in identification or in how the first screen looks
```

---

## 💾 保存文件与本地数据

*Save files and local data*

把结果存成 JSON、CSV、Markdown、HTML 文件，或者把网页存在本地的数据留下来，下次打开接着用。

*Save results as JSON, CSV, Markdown, or HTML files — or keep the data a site stores on your machine so you can pick up where you left off.*

共 **7** 个案例

### 1. 📝 HN 首页存成 Markdown

*Save the HN homepage as Markdown*

- **难度**: 🟢 Easy
- **技术栈**: 打开网页 + 整理列表 + 存成文件 / open page + tidy the list + save a file

**描述**: 把 HN 首页的新闻列表整理成一份 Markdown 文件，标题、分数、作者、链接一样不少。

*Turn the HN homepage news list into one Markdown file with titles, scores, authors, and links kept intact.*

**Prompt**:

```
打开 https://news.ycombinator.com，
把首页前 10 条新闻整理出来，每条要有标题、分数、作者、链接四项。
保存成 Markdown 文件 hn_digest.md，放在当前目录。
文件第一行写 “# Hacker News 今日精选”。
```

*English prompt*

```
Open https://news.ycombinator.com and pull the top 10 stories from the homepage, each with title, score, author, and link. Save it all as a Markdown file named hn_digest.md in the current folder, with “# Hacker News 今日精选” as the first line.
```

---

### 2. 📥 仓库页面完整存一份

*Keep a full copy of a repo page*

- **难度**: 🟢 Easy
- **技术栈**: 打开网页 + 整页存档 + 两次对比 / open page + archive the page + compare twice

**描述**: 把仓库页面原封不动地存成一个网页文件，方便之后离线打开或再分析。

*Keep a repo page exactly as it is in one web file, so you can open or re-examine it offline later.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4，等页面完全加载。
把整个页面原封不动地存成本地文件 browser4_repo.html。
然后离线再打开这个文件读一次。
最后告诉我两种方式读到的页面大标题是否一致。
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4 and wait for it to fully load. Save the page exactly as it is to a local file, browser4_repo.html. Then reopen that file offline and read it once. Tell me whether the big heading comes out the same both ways.
```

---

### 3. 🧾 网页基本信息写成 JSON

*Page details saved as JSON*

- **难度**: 🟡 Medium
- **技术栈**: 打开网页 + 收集信息 + 存成文件 / open page + gather details + save a file

**描述**: 记下页面的标题、浏览器信息、窗口大小、网页存在本地的数据和页面上的描述信息。

*Capture the page title, browser info, window size, the data the page keeps locally, and the page's description tags.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4，等页面完全加载。
收集这些信息：页面标题、浏览器标识、窗口的宽和高、网页存在本地的全部数据、页面上所有描述信息的名称和内容。
把这些内容写进 JSON 文件 github_env.json，保存在本地。
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4 and wait for it to fully load. Collect the page title, the browser identifier, the window width and height, everything the page keeps stored locally, and the name and content of every description tag on the page. Write it all into a JSON file called github_env.json on your machine.
```

---

### 4. 🍪 登录状态存取，下次免登录

*Keep your login for next time*

- **难度**: 🟡 Medium
- **技术栈**: 保存登录状态 + 导出文件 + 下次接着用 / keep the login + export a file + reuse next time

**描述**: 把当前登录状态存成一个文件，下次直接接着用，不用重新登录一遍。

*Save your current login to a file and reuse it next time, so you never log in twice.*

**Prompt**:

```
打开 https://gitee.com，
把当前的登录状态和网页本地保存的数据一起导出成一个 JSON 文件 github_session.json，保存在本地。
下次运行时加载这个文件，就能直接回到登录状态。
```

*English prompt*

```
Open https://gitee.com and export your current login together with the data the page keeps locally into one JSON file, github_session.json, saved on your machine. Next time, loading that file puts you straight back into the logged-in state.
```

---

### 5. 📤 百科页面主图批量下载

*Download all lead images from encyclopedia pages*

- **难度**: 🟡 Medium
- **技术栈**: 打开多个页面 + 找主图 + 批量下载 / open several pages + find lead images + save them all

**描述**: 打开几个百科页面，找到右侧信息框里的主图，一张张存到本地目录。

*Open a few encyclopedia pages, find the lead image in each right-hand info box, and save them all into one local folder.*

**Prompt**:

```
打开 https://baike.baidu.com/item/网页爬虫，找到右侧信息框里的主图，下载保存到 downloads/wiki_images/web_scraping.jpg。
然后打开 https://baike.baidu.com/item/浏览器 和 https://baike.baidu.com/item/自动化测试，分别把信息框主图存到 downloads/wiki_images/ 目录，保留原始文件名，或者用页面名命名。
最后告诉我存下了哪些文件。
```

*English prompt*

```
Open https://baike.baidu.com/item/网页爬虫, find the main image in the right-side info box, and download it to downloads/wiki_images/web_scraping.jpg. Then open https://baike.baidu.com/item/浏览器 and https://baike.baidu.com/item/自动化测试, save each info-box image into downloads/wiki_images/, keeping the original filename or naming it after the page. Finally tell me which files you saved.
```

---

### 6. 🗃️ 网页本地数据读写与保留

*Read, write, and keep local page data*

- **难度**: 🟡 Medium
- **技术栈**: 列出本地数据 + 写入一项 + 刷新验证 / list local data + write one entry + check after refresh

**描述**: 在 Gitee 上看网页存了哪些本地数据：列出来、写一条进去、刷新后确认还在，再删掉。

*On Gitee, see what data the page keeps locally: list it, write one entry, check that it survives a refresh, then remove it.*

**Prompt**:

```
打开 https://gitee.com，等页面加载完，列出网页在本地保存的所有数据项名称，应该能看到一些 Gitee 自己的。
再写入一项 b4_demo，值用当前时间。
刷新页面后再看一遍，确认 b4_demo 还在。
最后把这一项删掉。
```

*English prompt*

```
Open https://gitee.com, wait for it to load, and list the names of everything the page keeps stored locally — you should see some Gitee-owned entries. Then write one entry called b4_demo with the current time. Refresh the page and look again to make sure b4_demo is still there. Finally delete that entry.
```

---

### 7. 📤 页面图片批量下载到目录

*Download page images into a folder*

- **难度**: 🟡 Medium
- **技术栈**: 找到图片 + 批量下载 + 存到目录 / find images + download them all + save to a folder

**描述**: 找到页面里引用的图片，批量存到指定目录，保留原始文件名。

*Find the images a page refers to, save them in bulk into a folder, and keep the original filenames.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4，
找出说明区域里所有图片的地址，相对地址补成完整地址。
把其中前 3 张下载到 downloads/browser4_imgs/，保留原始文件名。
最后告诉我下载了哪些文件。
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4 and find every image address inside the description area, turning relative addresses into full ones. Download the first 3 into downloads/browser4_imgs/, keeping the original filenames. Finally tell me which files you downloaded.
```

---

## 🐝 一台不够就多开几台

*One browser isn't enough — open several*

同一件事拆给多个浏览器同时做，快很多；需要时还能换不同出口 IP。

*Split one job across several browsers at once — much faster, and you can switch the exit IP when needed.*

共 **7** 个案例

### 1. 🛒 一次采集 100 个商品页

*Scrape 100 product pages at once*

- **难度**: 🟡 Medium
- **技术栈**: 同时开多个浏览器 + 批量采集 100 页 / many browsers at once + bulk scrape 100 pages

**描述**: ScrapeMe Live 是个专门给人练手的示例网店(scrapeme.live/shop)，约 755 个商品，没有反爬、页面规整。把 100 个商品页的网址列成一份清单，交给多个浏览器一起跑。

*ScrapeMe Live (scrapeme.live/shop) is a practice shop with about 755 products, no anti-bot tricks, and clean pages. Put 100 product-page links in a list and have several browsers work through it together.*

**Prompt**:

```
打开 https://scrapeme.live/shop，这是练习用的示例商店，大约 755 个商品。
先把列表页翻一遍，收集 100 个商品详情页的网址。
让多个浏览器同时打开这些页面，每个页面记下：网址、标题、价格、商品编号、图片、分类。
结果存成 scrapeme_100.json 或 CSV。
最后告诉我：这 100 个商品的价格最低、最高、平均各是多少，哪个分类出现最多，有没有没打开成功的页面。
```

*English prompt*

```
Open https://scrapeme.live/shop — a practice store with about 755 products. Browse the listing pages first and collect 100 product-page links. Have several browsers open them at the same time and record each one's URL, title, price, product code, image, and category. Save the results as scrapeme_100.json or CSV. Then tell me the lowest, highest, and average price, the most common category, and whether any page failed to open.
```

---

### 2. 📊 盯着进度，失败就补跑

*Watch progress, retry what fails*

- **难度**: 🟡 Medium
- **技术栈**: 分批派活 + 盯进度 + 失败补跑 / hand out jobs + track progress + retry failures

**描述**: 活干得久时不用一直干等，可以隔几秒看一次整体进度；哪几个页面失败就列出来重跑。

*For long jobs you don't have to sit and wait — check overall progress every few seconds, list any pages that failed, and run them again.*

**Prompt**:

```
把 50 个网址列成一份清单，交给多个浏览器去处理。
每隔 5 秒看一次整体进度，直到全部 50 个都成功、没有卡住或失败的。
如果中间有失败的，把失败的网址列出来，重新跑一遍。
补跑完告诉我最终结果。
```

*English prompt*

```
Put 50 links in one list and hand them to several browsers. Check overall progress every 5 seconds until all 50 succeed with none stuck or failed. If any fail, list those links and run them again. Tell me the final result once the retries finish.
```

---

### 3. 🧠 一个队列，谁空谁领活

*One queue, whoever is free takes the next job*

- **难度**: 🔴 Hard
- **技术栈**: 多份清单 + 自动分活 + 汇总 / several lists + auto-split work + merge

**描述**: 可以把几份清单陆续交上去，哪个浏览器空下来就自动接下一个任务，不用自己分配。

*Submit several lists one after another; whichever browser frees up automatically takes the next job — no manual assigning.*

**Prompt**:

```
一份任务清单里放三类活：
- Hacker News 首页前 5 条标题和分数
- 维基百科当天的特色条目
- httpbin.org/ip 显示的出口 IP
每类各 4 个网址。
同时开 2 个浏览器，把三类任务一起交上去，让它们自动分着干。
全部跑完后把三份结果合在一起，顺便看看两个浏览器的活是不是分得差不多。
```

*English prompt*

```
One task list, three kinds of work: top 5 Hacker News titles and scores, Wikipedia's featured article of the day, and the exit IP shown by httpbin.org/ip (4 links each). Open 2 browsers, submit all three kinds together, and let them split the work automatically. When everything is done, merge the three result sets and check whether the two browsers got roughly equal loads.
```

---

### 4. 🔀 换不同出口 IP 批量跑

*Rotate exit IPs across a big run*

- **难度**: 🔴 Hard
- **技术栈**: 换出口 IP + 每个浏览器独立 / rotate exit IP + one per browser

**描述**: 每个浏览器换一次新的出口 IP，适合不想让同一个 IP 一直在请求的场景。

*Each browser gets a fresh exit IP — handy when you don't want one IP making all the requests.*

**Prompt**:

```
准备好可以换不同出口 IP 的方式。
同时开 5 个浏览器，每个浏览器去访问 httpbin.org/ip，一共访问 10 次。
看看每次显示的出口 IP 是不是都不一样。
如果有重复的，就多开几个浏览器再试一次。
```

*English prompt*

```
Set up a way to switch exit IPs. Open 5 browsers and have each visit httpbin.org/ip, 10 visits in total. Check whether every visit shows a different exit IP. If any repeat, open more browsers and try again.
```

---

### 5. 🗂️ 先登录一次，后面一直保持

*Log in once, stay logged in*

- **难度**: 🔴 Hard
- **技术栈**: 同一身份连续访问 + 每次换新身份 / same identity + fresh identity each time

**描述**: 让同一个浏览器里的多个任务共用一份登录状态，适合“先登录、后面多次访问都不掉线”的场景。

*Let several tasks in the same browser share one login state — great for “log in once, then keep visiting without getting logged out”.*

**Prompt**:

```
准备好换出口 IP 的方式后，做两次对比，目标都是访问 httpbin.org/ip：
- 第一种：同一个浏览器连续访问 9 次，出口 IP 应该一直是同一个（保持同一个身份）
- 第二种：每个网址都换一个全新身份，每次出口 IP 都不一样
把两种结果摆在一起，说说各自适合什么情况。
```

*English prompt*

```
With IP switching set up, run the same httpbin.org/ip task twice: one browser visits 9 times in a row and should keep the same exit IP (one identity throughout); every link gets a brand-new identity, so each visit shows a different IP. Compare the two results and explain when each fits.
```

---

### 6. 📡 多个新闻站一起抓，再合并头条

*Scrape several news sites, then merge headlines*

- **难度**: 🔴 Hard
- **技术栈**: 多个新闻站 + 分组抓取 + 合并去重 / many news sites + grouped scrape + merge and dedupe

**描述**: 不同新闻站页面结构不一样，所以分成几组分别处理；先统一抓标题和链接，再按各站特点补抓。

*News sites have different layouts, so handle them in groups: first grab titles and links everywhere, then refine site by site.*

**Prompt**:

```
同时打开 5 个新闻首页：Hacker News、Reddit 的 r/tech、TechCrunch、The Verge、Ars Technica。
按页面长相分三组，同时抓取每组的头条标题和链接。
抓完把结果全部合在一起，标题重复的只留一条。
数一数每条新闻被几个站同时提到，整理成一份热度简报：三个站以上算很热，两个站算中等，只有一个站单独出现。
```

*English prompt*

```
Open 5 news homepages at once: Hacker News, Reddit r/tech, TechCrunch, The Verge, Ars Technica. Split them into 3 groups by how the page looks and grab each group's headlines and links at the same time. Merge everything and keep one copy of any repeated headline. Count how many sites mention each story and produce a heat digest: 3+ sites is hot, 2 is medium, single-site is listed alone.
```

---

### 7. 🏗️ 多个测试站批量抽取，对比效果

*Extract across test sites, compare results*

- **难度**: 🔴 Hard
- **技术栈**: 三个示例站 + 同一套字段 + 对比效果 / three test sites + one field set + compare results

**描述**: 在几个不同难度的示例站上，用同一套商品字段去抽，对比每个站抽得准不准、全不全、稳不稳。

*Use one set of product fields across several practice sites of increasing difficulty, and compare how accurate, complete, and stable each site turns out.*

**Prompt**:

```
用同一套商品字段，在三个不同难度的示例站上各抽一遍：
- 简单：books.toscrape.com
- 中等：scrapeme.live/shop
- 较难：quotes.toscrape.com/js（内容靠脚本后加载）
同时开多个浏览器分别去抽，结果放在一起对比每个站：
抽出来的值对不对、哪些字段三个站都抽到了、每页大概能抽多少条、页面结构变了还抽不抽得到。
最后输出一张“站点 × 字段 × 抽取效果”的表格。
```

*English prompt*

```
Use the same set of product fields on three practice sites of increasing difficulty: easy — books.toscrape.com; medium — scrapeme.live/shop; harder — quotes.toscrape.com/js (content loads after the page runs scripts). Have several browsers extract from each in parallel, then compare per site: are the values correct, which fields came through on all three, roughly how many rows each page yields, and does it still work when the layout changes. Finally output a "site × field × quality" table.
```

---

## 🤖 自主完成任务

*Finish tasks on its own*

用一句话说清目标，它自己决定打开哪些页面、点哪里、填什么，一直做到把事情办完。

*State the goal in one sentence; it decides which pages to open, where to click, and what to fill in, and keeps going until the job is done.*

共 **6** 个案例

### 1. 🎓 一句话做网页调研

*Web research from one sentence*

- **难度**: 🔴 Hard
- **技术栈**: 多页搜索 + 汇总 + 给结论 / search many pages + sum up + draw conclusions

**描述**: 给一个主题，它自己开多个标签页搜资料、汇总，给出结论和链接。

*Give it a topic and it opens several tabs, gathers information, sums it up, and hands back conclusions with links.*

**Prompt**:

```
帮我调研一下 “AI 浏览器自动化” 这个方向。
打开 DuckDuckGo 和 Bing 各搜一次，看看两边搜索结果前 10 条里都出现了哪些公司和项目。
挑出你觉得最值得关注的 5 个，每个用一句话介绍，并附上链接。
```

*English prompt*

```
Research the topic “AI browser automation” for me. Open DuckDuckGo and Bing and run one search on each, then look at which companies and projects show up in the top 10 results on both. Pick the 5 most worth watching, describe each in one sentence, and include the links.
```

---

### 2. 📈 自动生成竞品对比表

*Auto-built competitor comparison*

- **难度**: 🔴 Hard
- **技术栈**: 多站采集 + 多维度对比 + 出表 / visit many sites + compare dimensions + build a table

**描述**: 把两个或多个竞品站看一遍，拼成一张结构清楚的对比表。

*Walk through two or more competitor sites and assemble a clean side-by-side comparison table.*

**Prompt**:

```
帮我对比 Browser4 和 Playwright 两个项目。
各自看 GitHub 仓库的说明、最近的发布、还没关闭的问题数量。
再打开各自官网的首页，提取一句话介绍、支持哪些编程语言、最近一次更新时间。
最后生成一张结构化的对比表。
```

*English prompt*

```
Compare Browser4 and Playwright for me. Look at each project's GitHub description, recent releases, and how many issues are still open. Then open each project's homepage and pull out a one-sentence pitch, which programming languages it supports, and when it was last updated. Finally build a structured comparison table.
```

---

### 3. 🧠 一组页面批量体检

*Health-check a group of pages*

- **难度**: 🟡 Medium
- **技术栈**: 逐页打开 + 检查关键内容 + 出报告 / open each page + check key content + write a report

**描述**: 挨个打开一组真实页面，看能不能正常加载、关键内容在不在、有没有报错。

*Open a set of real pages one by one and check that they load, key content is present, and nothing errors out.*

**Prompt**:

```
巡检下面这些页面，每个都记录：打开后的状态、最终网址、页面标题是否存在、页面大标题是否存在、页面上有多少个可点击的链接、正文文字是否超过 100 个字。
1. https://news.ycombinator.com
2. https://gitee.com/platon.AI/Browser4
3. https://baike.baidu.com/item/网页爬虫
4. https://developer.mozilla.org/en-US/docs/Web/API/Document
最后出一份巡检报告，标出哪些页面有问题，比如标题为空或者根本打不开。
```

*English prompt*

```
Check the pages below and record for each: the status when opened, the final address, whether the page title exists, whether the main heading exists, how many clickable links there are, and whether the body text runs past 100 characters.
1. https://news.ycombinator.com
2. https://gitee.com/platon.AI/Browser4
3. https://baike.baidu.com/item/网页爬虫
4. https://developer.mozilla.org/en-US/docs/Web/API/Document
Then produce a report flagging the pages that have problems, such as an empty title or a page that will not open.
```

---

### 4. 🔁 登录后取数据再登出

*Log in, fetch data, log out*

- **难度**: 🔴 Hard
- **技术栈**: 检查登录 + 取数据 + 保存状态 / check the login + fetch data + keep the state

**描述**: 先确认登录状态，没登录就停下来让你手动登；登录后取到数据，再把状态存下来。

*Check whether you are logged in, pause for you to log in by hand if not, fetch the data, then keep the login for later.*

**Prompt**:

```
打开 https://gitee.com，看看我有没有登录。
如果没登录就停下来，让我手动登录，登录完告诉我一声。
登录后打开 https://gitee.com/platon.AI/Browser4，把我自己提的最近 5 条问题取出来，
再把登录状态存到本地 github_session.json，方便下次使用。
```

*English prompt*

```
Open https://gitee.com and check whether I am logged in. If not, stop and let me log in by hand, and tell me when you are ready to go on. Once logged in, open https://gitee.com/platon.AI/Browser4, pull out the last 5 issues I filed myself, then save the login locally as github_session.json for next time.
```

---

### 5. 💬 跑到一半插话纠正

*Step in halfway through*

- **难度**: 🔴 Hard
- **技术栈**: 自动执行 + 卡住时接手 + 接着跑 / run on its own + you take over + it carries on

**描述**: 它卡住的时候你接手一次，处理完再让它接着跑。

*When it gets stuck, you take over once, then let it carry on.*

**Prompt**:

```
让 agent 打开 https://gitee.com，先自己试着登录，会失败，因为没有账号密码。
它提示需要我手动登录时，我登录完按回车。
然后它继续：打开 Browser4 仓库，读一读首页说明最上面的内容。
```

*English prompt*

```
Have the agent open https://gitee.com and try to log in on its own — it will fail, since it has no account or password. When it asks me to log in by hand, I log in and press Enter. Then it continues: open the Browser4 repo and read the top of the description on the front page.
```

---

### 6. 🧠 中途改主意，让它重做

*Change your mind mid-task*

- **难度**: 🔴 Hard
- **技术栈**: 开始任务 + 中途叫停 + 换目标继续 / start a task + stop midway + continue with a new goal

**描述**: 任务跑偏了就叫停，换一个说法，再让它从当前进度继续。

*If the task goes off track, stop it, rephrase what you want, and let it continue from where it is.*

**Prompt**:

```
让 agent 开始一个任务：打开 news.ycombinator.com。
等它刚开始打开页面时叫停。
然后把任务改成：打开 gitee.com/platon.AI/Browser4，读最近 5 条发布记录。
让它接着做完，完成后把结果告诉我。
```

*English prompt*

```
Start an agent task: open news.ycombinator.com. Stop it just as it begins opening the page. Then change the task to: open gitee.com/platon.AI/Browser4 and read the 5 most recent release notes. Let it carry on to the end and tell me the result when it finishes.
```

---

## 🔧 进阶玩法 · 开发与排错

*Advanced · build and troubleshoot*

让页面按你的想法变个样、应付各种弹窗、钻进内嵌的小窗口、看清页面加载时的每个请求——都是能直接看到结果的活儿。

*Make a page behave the way you want, handle every kind of pop-up, look inside embedded mini-windows, and see every request a page makes — all with results you can see for yourself.*

共 **7** 个案例

### 1. ⚡ 把页面外链改成新窗口打开

*Open every outbound link in a new window*

- **难度**: 🟡 Medium
- **技术栈**: 打开网页 + 改外链行为 + 截图 / open the page + change link behaviour + screenshot

**描述**: 打开 HN，把所有指向站外的链接改成点开在新窗口显示，并加一条虚线标记。

*On HN, make every outbound link open in a new window and mark each one with a dashed underline.*

**Prompt**:

```
打开 https://news.ycombinator.com，
把页面上所有指向站外的链接都改成在新窗口打开，再给它们加一条蓝色虚线作标记。
然后截一张整页长图，保存成 hn_links_highlighted.png。
最后告诉我一共改了多少个外链。
```

*English prompt*

```
Open https://news.ycombinator.com and make every outbound link open in a new window, then mark each one with a blue dashed underline. Take a full-page screenshot and save it as hn_links_highlighted.png. Finally tell me how many outbound links you changed.
```

---

### 2. 💬 三种弹窗分别应对

*Handle all three kinds of pop-ups*

- **难度**: 🟡 Medium
- **技术栈**: 点开弹窗 + 分别应对 + 读结果 / open each pop-up + respond + read the result

**描述**: 在一个专门练手的页面上，处理提示框、确认框和输入框三种弹窗。

*On a practice page built for this, handle all three pop-up kinds: a notice, a yes/no question, and a text box.*

**Prompt**:

```
打开 https://the-internet.herokuapp.com/javascript_alerts，页面上有三个按钮。
依次点开：提示框直接点确定，确认框选取消，输入框里填 “Browser4” 再点确定。
每处理完一个，读一下页面下方显示的结果文字。
最后告诉我三次分别显示了什么。
```

*English prompt*

```
Open https://the-internet.herokuapp.com/javascript_alerts — there are three buttons on the page. Click each in turn: accept the notice, cancel the yes/no question, and type “Browser4” into the text box before accepting. After each one, read the result line shown below the buttons. Finally tell me what each of the three showed.
```

---

### 3. 🖼️ 钻进页面里的小窗口读内容

*Look inside the mini-windows embedded in a page*

- **难度**: 🔴 Hard
- **技术栈**: 列小窗口 + 逐个进入 + 读文字 / list mini-windows + enter each + read the text

**描述**: 页面里套着小窗口，它能一层层进去，把里面的文字读出来。

*When a page has windows nested inside it, it can go in level by level and read the text found there.*

**Prompt**:

```
打开 https://the-internet.herokuapp.com/nested_frames，这个页面套了好几层小窗口。
先列出最外层的几个小窗口，再分别进去读里面的文字。
然后打开 https://the-internet.herokuapp.com/iframe，进到那个内嵌窗口里，读它的大标题。
最后告诉我两个页面的嵌套结构有什么不同。
```

*English prompt*

```
Open https://the-internet.herokuapp.com/nested_frames — this page has several layers of mini-windows. List the outermost ones, then go into each and read the text inside. Then open https://the-internet.herokuapp.com/iframe, step inside that embedded window, and read its main heading. Finally tell me how the nesting differs between the two pages.
```

---

### 4. 🎯 把本地文件传上去

*Send a local file up to a page*

- **难度**: 🔴 Hard
- **技术栈**: 选本地文件 + 点上传 + 核对结果 / pick a local file + send it up + check the result

**描述**: 找到页面上真正的选文件按钮，把一个本地文件传上去，再核对对方收到的名字。

*Find the page's real file picker, send a local file up, and check the name the other side receives.*

**Prompt**:

```
打开 https://the-internet.herokuapp.com/upload，页面上有选文件的地方和上传按钮。
把项目里任意一个 .md 文件，比如 README.md，选进去传上，然后点上传按钮。
最后告诉我页面显示的上传成功提示，以及对方收到的文件名和我选的是否一致。
```

*English prompt*

```
Open https://the-internet.herokuapp.com/upload — the page has a file picker and a send button. Pick any .md file from the project, such as README.md, send it up, and click the button. Finally tell me the success message the page shows, and whether the filename received matches the one I picked.
```

---

### 5. 🛡️ 看清页面加载时的每个请求

*See every request a page makes while loading*

- **难度**: 🔴 Hard
- **技术栈**: 记录所有请求 + 按大小排序 + 导出文件 / record every request + sort by size + export a file

**描述**: 抓下打开页面时后台发出的每个请求，按大小排前 5，再导出成一份抓包记录。

*Capture every request the page makes while loading, rank the top 5 by size, and export the whole thing as one capture file.*

**Prompt**:

```
打开 https://news.ycombinator.com，等页面完全加载，包括后台陆续发出的请求。
把这次打开产生的每个请求都列出来：请求方式、网址、返回状态、资源类型、大小。
按大小从大到小取前 5 个。
再把完整记录导出成一份抓包记录，保存为 hn.har 文件。
```

*English prompt*

```
Open https://news.ycombinator.com and wait for it to finish loading, including the requests it keeps making in the background. List every request this page load made: method, address, response status, resource type, and size. Take the top 5 by size, largest first. Then export the full record as one capture file named hn.har.
```

---

### 6. 🛡️ 拦住图片，看看页面变啥样

*Block the images and see what is left*

- **难度**: 🟡 Medium
- **技术栈**: 拦住图片 + 刷新看效果 + 恢复 / block the images + refresh + restore

**描述**: 让页面上所有图片都不加载，刷新后看看还剩什么，再恢复原样。

*Stop every image on the page from loading, refresh to see what remains, then put things back to normal.*

**Prompt**:

```
先打开 https://news.ycombinator.com 看一眼，确认有图片在加载。
然后加一条规则：所有图片请求都不要加载，直接返回空白。
刷新页面，列出被拦下的图片请求，截一张新的长图保存成 hn_no_images.png。
最后取消这条规则，恢复正常加载。
```

*English prompt*

```
First open https://news.ycombinator.com and take a look, confirming that images are loading. Then add a rule: let no image request load, returning empty instead. Refresh the page, list the image requests that were blocked, and take a new full-page screenshot saved as hn_no_images.png. Finally remove the rule and restore normal loading.
```

---

### 7. ⚙️ 记录页面运行时的性能

*Record how the page performs*

- **难度**: 🔴 Hard
- **技术栈**: 记录性能 + 模拟浏览 + 找最耗时 / record performance + browse + find the slowest steps

**描述**: 一边正常浏览一边记录页面的性能数据，最后找出最耗时的 3 个环节。

*Record performance while browsing normally, then find the 3 most time-consuming steps.*

**Prompt**:

```
打开 https://news.ycombinator.com，开始记录页面运行时的性能数据。
接下来 10 秒里像正常用户一样操作：滚动几下页面、点一个链接、再返回。
10 秒后停止记录。
把结果文件的路径告诉我，并列出最耗时的 3 个环节，写明名字和占比。
```

*English prompt*

```
Open https://news.ycombinator.com and start recording performance data while the page runs. For the next 10 seconds, act like a normal visitor: scroll a few times, click a link, and come back. After 10 seconds, stop recording. Tell me the path of the result file and list the 3 most time-consuming steps, with names and percentages.
```

---

## 🗄️ 把页面当成表格来查

*Query the page like a table*

把页面上的内容当成一张表格来查,像筛选表格那样按条件挑出你要的东西。
还能按元素在屏幕上的实际位置和大小来找,页面改版了也不容易失效。

*Treat what's on the page as a table and pick out what you need by condition, just like filtering a sheet.
You can also find things by their on-screen position and size, so a redesign won't easily break it.*

共 **6** 个案例

### 1. 📋 两种找商品的方法对比

*Compare two ways to find products*

- **难度**: 🟢 Easy
- **技术栈**: 扫描商品 + 两种找法 + 对比结果 / Scan products + two find methods + compare

**描述**: 打开模拟商店 ScrapeMe Live 的首页,先按元素的样式名查一遍商品,再按它在屏幕上的实际位置和大小查一遍,比比两边的结果。

*Open a mock store's homepage and find the products twice: once by element style name, once by their on-screen position and size. Compare the results.*

**Prompt**:

```
打开 https://scrapeme.live/shop/,这是模拟商店 ScrapeMe Live 的首页。
用两种方式各找一遍商品:一种按元素的样式名找,一种按它在屏幕上的实际位置和大小来找。
后一种要跳过太窄的、没图的、文字太少的占位卡片。
两种各取前 16 条,比比看数量和字段有没有差别。
```

*English prompt*

```
Open https://scrapeme.live/shop/ — the homepage of a mock store.
Find the products two ways: once by the element's style name, once by its on-screen position and size.
The second way should skip placeholders that are too narrow, have no image, or carry too little text.
Take the top 16 from each and compare counts and fields.
```

---

### 2. 🎯 挑出指定价位的书

*Pick books in a set price range*

- **难度**: 🟡 Medium
- **技术栈**: 列出书单 + 按价格挑 + 从高到低排 / List books + filter by price + sort high to low

**描述**: 在一个静态电商练习站上,先把所有书的标题和价格列出来,再挑出价格在 50 到 60 英镑之间的书。

*On a static e-commerce practice site, list every book's title and price, then pick the ones priced between £50 and £60.*

**Prompt**:

```
打开 https://books.toscrape.com/catalogue/page-1.html,这是 Books to Scrape 的商品列表页。
先列出所有书的标题和原始价格。
再挑出价格在 50 到 60 英镑之间的书,按价格从高到低排。
把结果列给我。
```

*English prompt*

```
Open https://books.toscrape.com/catalogue/page-1.html — the Books to Scrape product list.
First list every book's title and raw price.
Then pick the books priced between £50 and £60 and sort them from high to low.
Give me the result.
```

---

### 3. 📊 数一数每个品类多少商品

*Count items in every category*

- **难度**: 🟡 Medium
- **技术栈**: 数出品类商品 + 从多到少排 + 找出最大 / Count items per category + sort + find largest

**描述**: 模拟商店的侧边栏按品类列着商品。把每个品类各有多少件商品数出来,找出最大的那个品类。

*The mock store lists items by category in its sidebar. Count how many items each category has and find the biggest one.*

**Prompt**:

```
打开 https://scrapeme.live/shop/,这是模拟商店 ScrapeMe Live 的首页。
侧边栏每个品类名字后面都带着商品数,比如「Cricket (15)」。
帮我把每个品类各有多少个商品数出来,从多到少排。
取前 10 个,告诉我哪个品类商品最多。
另外留意一下括号里的数字,可以和数出来的结果对一对。
```

*English prompt*

```
Open https://scrapeme.live/shop/ — the homepage of a mock store.
In the sidebar, each category name carries an item count, like "Cricket (15)".
Count how many products each category has and sort from most to fewest.
Take the top 10 and tell me which category has the most.
Also check the number in brackets against what you counted.
```

---

### 4. 🔗 高分书和高价书对照

*High-rated vs high-priced books*

- **难度**: 🟡 Medium
- **技术栈**: 挑两组书 + 标清归属 + 找重叠 / Pick two groups + label each + find overlap

**描述**: 这个站把评分和价格都写在书卡上。把「4 星以上」和「55 英镑以上」两组书分别挑出来,再看看有没有书同时属于两组。

*The site writes rating and price on each book card. Pull out the "4 stars or higher" and "above £55" groups, and see if any book is in both.*

**Prompt**:

```
打开 https://books.toscrape.com/catalogue/page-1.html,这是 Books to Scrape 的商品列表页。
挑出两组书:一组是评分 4 星以上的,一组是价格 55 英镑以上的。
把两组各自列出来,标清楚每本书属于哪一组。
最后告诉我,有没有书同时出现在两组里。
```

*English prompt*

```
Open https://books.toscrape.com/catalogue/page-1.html — the Books to Scrape product list.
Pick two groups of books: ones rated 4 stars or higher, and ones priced above £55.
List both groups and mark which group each book belongs to.
Finally tell me whether any book shows up in both groups.
```

---

### 5. 🔍 全文搜品牌和价格

*Search a page for a brand and prices*

- **难度**: 🟢 Easy
- **技术栈**: 搜品牌名 + 搜价格 + 数出结果 / Search brand + search prices + count results

**描述**: 不用写查询,直接在页面上搜两种东西:品牌名「Nike」出现在哪些地方,以及页上一共多少个像 £XX.XX 这样的价格。

*No query needed — just search the page for two things: which spots mention the brand "Nike", and how many £XX.XX prices it has.*

**Prompt**:

```
打开 https://scrapeme.live/shop/,这是模拟商店 ScrapeMe Live 的首页。
先搜一下「Nike」,看看页面上哪些商品标题提到了 Nike,把附近的文字一起带出来。
再搜一遍页面上所有的价格,价格长这样:£XX.XX。
最后告诉我:
- 有哪些商品标题提到了 Nike
- 页上一共有多少个 £XX.XX 这样的价格
```

*English prompt*

```
Open https://scrapeme.live/shop/ — the homepage of a mock store.
First search for "Nike" and show which product titles mention it, along with the surrounding text.
Then search the page for every price, which look like £XX.XX.
Finally tell me:
- which product titles mention Nike
- how many £XX.XX prices the page has in total
```

---

### 6. 📷 分清商品主图和缩略图

*Tell hero images from thumbnails*

- **难度**: 🟡 Medium
- **技术栈**: 按大小找图 + 分清主图缩略图 + 记下地址 / Find by size + split hero/thumb + list addresses

**描述**: 商品详情页上有一堆图片,但主图通常最大。按图片在屏幕上的实际大小分别找出主图和缩略图,不用猜元素的样式名。

*A product page is full of images, but the hero image is usually the biggest. Find the hero and the thumbnails by their actual on-screen size, with no guessing at style names.*

**Prompt**:

```
打开 ScrapeMe Live 任意一个商品详情页。
页面里有很多图片,主图通常又大又清楚,缩略图很小。
帮我把最大的那张主图找出来,记下图片地址。
再把小号的缩略图找出来,记下它们各自的图片地址。
列出主图、第一张缩略图、最小缩略图这三个图片地址。
```

*English prompt*

```
Open any ScrapeMe Live product page.
The page has many images — the hero image is usually big and clear, thumbnails are small.
Find the biggest hero image and note its address.
Then find the small thumbnails and note their addresses.
List the addresses of the hero image, the first thumbnail, and the smallest thumbnail.
```

---

## 🕷️ 定时巡检 · 批量抓取

*Scheduled checks · bulk collection*

让助手隔一段时间自动跑一次、整站批量收集、把多步操作串起来一次跑完。

*Have the assistant run on a schedule, collect a whole site in bulk, and chain several steps into one run.*

共 **6** 个案例

### 1. ⏰ 定时巡看首页并找出变化

*Check a homepage on schedule and spot changes*

- **难度**: 🔴 Hard
- **技术栈**: 定时打开 + 前后对比 + 列出变化 / open on schedule + compare + list changes

**描述**: 每隔 15 分钟看一次 Hacker News 首页，有没有新内容，有变化就把多出来和少掉的标题列出来。

*Every 15 minutes, check the Hacker News homepage and list the headlines that appeared or disappeared.*

**Prompt**:

```
每隔 15 分钟自动跑一次，一共跑 4 次：
打开 https://news.ycombinator.com。
把这一页完整记下来，和上一次的记录对比。
如果内容有变化，把新增和消失的标题分别列出来。
跑完 4 次后，把 4 次巡检的汇总报告给我。
```

*English prompt*

```
Run automatically every 15 minutes, 4 times in total:
Open https://news.ycombinator.com.
Save the whole page and compare it with the previous run.
If anything changed, list the headlines that appeared and the ones that disappeared.
After 4 runs, give me an aggregated report of all four checks.
```

---

### 2. 📜 把一串操作一次跑完

*Run a chain of steps in one go*

- **难度**: 🟡 Medium
- **技术栈**: 多步串联 + 一次跑完 + 出错即停 / chain steps + run once + stop on error

**描述**: 把打开、跳转、记录、截图、关闭这几步串成一个流程，一条命令一次跑完。

*Chain open, navigate, capture, screenshot, and close into one flow that runs in a single go.*

**Prompt**:

```
按顺序把这些操作一次做完：
先打开 https://news.ycombinator.com（用干净的新窗口）。
再跳转到 https://gitee.com/platon.AI/Browser4。
把当前页面内容记下来，截图存到 screenshots/browser4_repo.png。
最后关闭浏览器。
把每一步结果告诉我，中途任何一步失败就停下。
```

*English prompt*

```
Do these steps in order, all in one go:
First open https://news.ycombinator.com in a clean new window.
Then go to https://gitee.com/platon.AI/Browser4.
Save the current page content and take a screenshot to screenshots/browser4_repo.png.
Finally close the browser.
Tell me the result of each step and stop if any step fails.
```

---

### 3. 🛒 批量抓商品页并自动分组

*Collect many product pages and auto-group them*

- **难度**: 🔴 Hard
- **技术栈**: 整站收集 + 自动分组 + 生成报告 / bulk collect + auto group + build report

**描述**: 先整站批量收集 40 个同类商品详情页，再让助手自动按页面结构把它们分门别类，生成一份可点开的报告和 Excel 表格。

*Bulk-collect 40 similar product pages, then let the assistant group them by page structure and generate a clickable report plus Excel sheets.*

**Prompt**:

```
先打开 demo.opencart.com，在电子产品分类下收集 40 个商品详情页，每页完整存下来。
再把这些页面交给助手做汇总分析：自动看出页面结构的不同模式并分组。
做完打开生成的报告，回答：一共分出几组？每组多少商品、共同的结构特点是什么？最主要的特征有哪些？
顺便告诉我报告旁边那个 Excel 表格存在哪。
```

*English prompt*

```
First open demo.opencart.com and collect 40 product detail pages under the electronics category, saving each page in full.
Then hand the pages to the assistant for a summary: automatically spot the different page-structure patterns and group them.
Open the generated report and answer: how many groups? How many products per group, and what structure do they share? What are the main features?
Also tell me where the Excel sheet beside the report was saved.
```

---

### 4. 🔁 定时任务的暂停与继续

*Pause and resume a scheduled task*

- **难度**: 🔴 Hard
- **技术栈**: 定时运行 + 暂停继续 + 保留记录 / run on time + pause/resume + keep history

**描述**: 一个定时任务可以中途暂停再继续，之前的记录都会保留，重开也不会丢。

*A scheduled task can pause and resume midway; earlier results are kept and survive a restart.*

**Prompt**:

```
启动一个定时任务：每 5 分钟打开 https://news.ycombinator.com，记下页面标题和前 3 条新闻的标题摘要，一共跑 6 次，任务名就叫「hn-titles」。
跑起来 3 分钟后暂停，再等 2 分钟后继续，让它跑完。
最后把 6 次结果列出来，也把任务当前的状态信息给我。
```

*English prompt*

```
Start a scheduled task: every 5 minutes open https://news.ycombinator.com, record the page title and the titles of the top 3 stories, run 6 times, and name the task "hn-titles".
After 3 minutes pause it, then resume 2 minutes later and let it finish.
Finally list the 6 results and give me the task's current status too.
```

---

### 5. 🔌 先把正文抓下来再写摘要

*Grab the main text, then summarize*

- **难度**: 🟡 Medium
- **技术栈**: 提取正文 + 压缩摘要 + 一并汇报 / extract text + summarise + report both

**描述**: 从页面里提取正文，再让助手压成一句话摘要，两个动作串起来。

*Pull the main text from a page, then have the assistant condense it into one sentence — two steps chained.*

**Prompt**:

```
打开 https://news.ycombinator.com，把首页正文内容提取出来。
再把它压成一句话摘要。
最后把正文一共多少字、摘要内容一起告诉我。
```

*English prompt*

```
Open https://news.ycombinator.com and extract the homepage main text.
Then condense it into a one-sentence summary.
Finally give me the character count and the summary together.
```

---

### 6. 📄 把一个文档整站转成 Markdown

*Turn a whole doc site into Markdown*

- **难度**: 🔴 Hard
- **技术栈**: 整站收集 + 逐页整理 + 生成目录 / bulk collect + clean pages + build index

**描述**: 把整个文档站批量收集下来，整理成结构清楚的 Markdown（保留标题层级、表格、代码和图片），再生成一份目录，方便直接喂给问答助手。

*Collect an entire documentation site and turn it into clean Markdown (keeping headings, tables, code, and image links), plus a table of contents — ready to feed to a Q&A assistant.*

**Prompt**:

```
把 MDN Web Docs 的 Web API 部分整站收集下来，整理成方便阅读的 Markdown 包，留着以后做问答用。
整体这样做：
从 Web API 文档目录开始，同域名往下抓两层。
每页只留正文，去掉导航、侧边栏、页脚；保留标题层级，表格转成 Markdown，代码原样保留，图片换成带说明文字的图片链接。
生成一份 Sitemap.md 目录，写清每个页面的路径、标题和大概字数。
最后告诉我：一共转了多少页、目录前 10 条是什么、最大的 3 个 .md 文件有多大。
```

*English prompt*

```
Collect the whole Web API section of MDN Web Docs and turn it into a clean Markdown bundle for later Q&A.
Do it like this:
Start from the Web API docs index and go two levels deep on the same domain.
Keep only the main content on each page, dropping nav, sidebar, and footer; keep heading levels, turn tables into Markdown, keep code as-is, and turn images into image links with captions.
Generate a Sitemap.md index with each page's path, title, and rough character count.
Finally tell me how many pages were converted, the first 10 entries in the index, and the size of the 3 largest .md files.
```

---

## 🖥️ 需要精细控制时的进阶用法

*Advanced moves when you need fine control*

想连上你自己开着的浏览器、把登录状态存下来下次接着用、或者调调窗口大小？这些更细的操作都在这里。

*Want to connect to a browser you already have open, save a login to reuse next time, or adjust the window size? The finer controls live here.*

共 **5** 个案例

### 1. 🔗 连上你正开着的 Chrome

*Connect to the Chrome you already have open*

- **难度**: 🟡 Medium
- **技术栈**: 看看能连哪个 + 直接连上 / list open browsers + connect

**描述**: 不想让工具再开一个新浏览器？直接连上你已经开着的那个，看看它有几个标签页、现在停在哪个网址。

*Don't want the tool to open yet another browser? Just connect to the one you already have open and see how many tabs it holds and which page is active.*

**Prompt**:

```
看看现在有哪些已经开着的浏览器可以连上去，列给我。
连上其中的第一个，告诉我它是什么版本、开了几个标签页、当前停在哪个网址。
```

*English prompt*

```
Show me which browsers are already open and can be connected to. Connect to the first one and tell me its version, how many tabs it has, and which page is active.
```

---

### 2. 🍪 看看并改动某个网站存下的登录信息

*Read and change a site's saved login info*

- **难度**: 🟡 Medium
- **技术栈**: 列出登录信息 + 读一项 + 加一项再删 / list saved info + read one + add and delete

**描述**: 针对某个网站，把存下来的登录信息列出来、读出来、临时加一条测试一下，再删掉，确认能正常读也能正常写。

*For one site, list its saved login info, read it, add a test entry to prove writing works, then remove it — confirming both read and write work.*

**Prompt**:

```
打开 https://gitee.com，把这个网站存下来的登录信息都列出来。
找找名字里带“sid”、看着像登录凭据的那条，把它的值和过期时间读给我。
再临时加一条测试用的（名字 b4test，值 hello），刷新页面后重新列一遍，确认真的加进去了。
确认后把这条测试的删掉。
```

*English prompt*

```
Open https://gitee.com and list all the login info it has saved. Find the one whose name contains "sid" and looks like a login token, and read out its value and expiry. Then add a temporary test entry (name b4test, value hello), refresh, list again, and confirm it's really there. Once confirmed, delete that test entry.
```

---

### 3. 💾 把登录状态存下来，下次接着用

*Save your login and pick it up next time*

- **难度**: 🔴 Hard
- **技术栈**: 存下登录状态 + 下次读回 / save login state + load it back

**描述**: 这次操作跑完，把整个浏览状态存到本地；下次直接读回来，就不用重新登录了。

*When this run ends, save the whole browsing state to disk; load it back next time so you don't have to log in again.*

**Prompt**:

```
打开 https://gitee.com，看看我现在是不是登录状态。
如果已经登录，就直接把登录状态存成 github_state.json。
如果还没登录，让我手动登录一下，我说“好了”之后再存。
存好把这次窗口关掉。
然后新开一次，把 github_state.json 读回来，再打开 https://gitee.com，确认还是登录状态。
```

*English prompt*

```
Open https://gitee.com and check whether I'm logged in. If I am, save the login state to github_state.json. If not, let me log in by hand, and save it once I say "done". Close this window when saved. Then start a fresh one, load github_state.json back, open https://gitee.com again, and confirm I'm still logged in.
```

---

### 4. 📐 换个窗口大小，看看还正常吗

*Change the window size and check it still works*

- **难度**: 🟢 Easy
- **技术栈**: 调整窗口大小 + 检查是否可见 / resize window + check visibility

**描述**: 把窗口调成电脑大小和手机大小，看看关键内容还在不在、按钮还能不能点。

*Shrink and grow the window between desktop and phone sizes to see whether key content is still there and buttons still work.*

**Prompt**:

```
打开 https://news.ycombinator.com，先按电脑大小（1440×900）看：
- 页面上能看到多少条新闻标题
- “More”链接还看不看得见
- 搜索框在不在屏幕里
然后把窗口调成手机大小（375×667），同样这三项再看一遍。
最后调回 1440×900，确认页面恢复正常。
```

*English prompt*

```
Open https://news.ycombinator.com and first look at it at desktop size (1440×900): how many news headlines are visible, whether the "More" link is still visible, and whether the search box is on screen. Then shrink the window to phone size (375×667) and check the same three things. Finally set it back to 1440×900 and confirm the page looks normal again.
```

---

### 5. 📈 给新闻页测一下加载快不快

*Measure how fast a news page loads*

- **难度**: 🟡 Medium
- **技术栈**: 测加载速度 + 三个关键指标 / measure load speed + three key figures

**描述**: 在真实新闻页上测页面加载快慢的几个关键指标，比如最大内容多久出现、点下去多久有反应、页面会不会跳。

*On a real news page, measure the key speed numbers — how long the biggest content takes to appear, how fast it responds to a click, and whether the layout jumps around.*

**Prompt**:

```
打开 https://news.ycombinator.com，等页面完全加载好。
测一下这次打开的加载速度，告诉我三个数：
- 最大的那块内容多久才显示出来
- 第一次点击或按键多久有反应
- 页面在加载时有没有明显跳动、跳动多不多
再告诉我从打开到现在一共过了多少毫秒。
```

*English prompt*

```
Open https://news.ycombinator.com and wait until it fully loads. Measure this run's speed and give me three figures: how long the biggest piece of content took to appear, how quickly the first click or key press responded, and whether the layout visibly jumped while loading, and how much. Also tell me how many milliseconds have passed since the page opened.
```

---

## 🌐 不同场景用不同浏览器

*A different browser for each job*

不是每个任务都该用同一种浏览器。发帖、要用你的登录状态，就连上你平时用的浏览器；只悄悄抓点公开页面，就后台安静跑；要大批量无人值守，就换个更轻更快的引擎。先看看现在有哪些浏览器可用，再挑最不打扰的那个。

*Not every task needs the same browser. To post or reuse your login, hook into the browser you already use. To quietly grab a few public pages, run in the background. For big unattended runs, switch to a lighter, faster engine. First see what browsers are available, then pick the least disruptive one.*

共 **8** 个案例

### 1. 📣 发一条推文，用你已登录的浏览器

*Post a tweet using your logged-in browser*

- **难度**: 🔴 Hard
- **技术栈**: 用已登录的浏览器 + 发帖 + 截图 / logged-in browser + post + screenshot

**描述**: 发帖、回复、点赞这类操作得用你已经登录的状态。连上你平时用的浏览器就行，不用重新登录，也不打扰你。

*Posting, replying, and liking need your existing login. Just hook into the browser you normally use — no signing in again, and it stays out of your way.*

**Prompt**:

```
在 https://x.com 上发一条推文，内容是「Browser4 多浏览器策略测试 🧪」。
用我平时已经登录好的浏览器来发，不用让我重新登录。
连上后打开发帖框，填好内容发出去，发完截一张图给我。
如果发现我还没登录，就让我手动登录一次，再接着发。
```

*English prompt*

```
Post a tweet on https://x.com that says "Browser4 multi-browser strategy test 🧪". Use the browser I'm already logged into — don't make me sign in again. Open the compose box, fill it in, post it, and send me a screenshot when it's done. If I'm not logged in, ask me to log in once, then continue.
```

---

### 2. 🕵️ 后台悄悄抓几个公开页面

*Quietly scrape a few public pages*

- **难度**: 🟡 Medium
- **技术栈**: 后台安静打开 + 抓取 + 自动关闭 / run in background + scrape + auto-close

**描述**: 不用登录、也没有登录墙的公开页面，就在后台安静打开，不弹窗、不打扰，抓完自动关掉。

*Public pages with no login wall can open quietly in the background — no windows, no fuss, closed when done.*

**Prompt**:

```
不用登录，去抓 Hacker News（news.ycombinator.com）和 Reddit 的 r/programming 今天最热的前 5 条标题和分数。
两个站都放在后台悄悄打开，别弹窗口，抓完整理成一张表。
最后把两个浏览器都关掉。
```

*English prompt*

```
Without logging in, grab today's top 5 trending titles and scores from Hacker News (news.ycombinator.com) and Reddit r/programming. Open both quietly in the background with no windows popping up, then put the results in one table. Close both when done.
```

---

### 3. 🚀 大批量无人值守，换个更轻的引擎

*Big unattended runs on a lighter engine*

- **难度**: 🔴 Hard
- **技术栈**: 换更轻的引擎 + 多开并行 + 汇总 / lighter engine + run several + merge

**描述**: 有一个更轻更快的浏览器，专为自动化而生，启动快、占内存少，适合大批量偷偷跑，还遵守网站的抓取规则。

*There's a lighter, faster browser built for automation: quick to start, light on memory, good for big background runs, and it respects sites' scraping rules.*

**Prompt**:

```
这次量大，用一个更轻更快的浏览器来跑，同时开 4 个一起干活。
三类任务混在一起：
- Hacker News 首页前 10 条标题和分数
- httpbin.org/ip，看看出口 IP 有没有在换
- DuckDuckGo 搜索前 5 条结果
三批结果汇总给我，跑完把浏览器都关掉，别占着资源。
```

*English prompt*

```
This is a big job, so use a lighter, faster browser and run 4 at the same time. Mix three kinds of work: top 10 Hacker News titles and scores; httpbin.org/ip, to see whether the exit IP keeps changing; top 5 DuckDuckGo results. Give me the three merged result sets, and shut the browsers down when done so they don't keep using resources.
```

---

### 4. 🤝 同一个任务，不同环节换不同浏览器

*One task, a different browser at each stage*

- **难度**: 🔴 Hard
- **技术栈**: 连上我的浏览器 + 后台抓取 + 回到浏览器发帖 / use my browser + background scrape + post at the end

**描述**: 真实的任务往往不止一种需求。拿登录状态、抓数据、发结果，每一步都用最合适的浏览器，串成一条流水线。

*Real tasks rarely have just one need. Getting login, scraping data, and publishing results each use the most fitting browser, chained into one pipeline.*

**Prompt**:

```
帮我调研一个竞品的官方博客、Twitter 上的公开动态、以及 GitHub 上的版本更新，最后把摘要发到 X。
分三步走：
1）先连上我平时用的浏览器，确认 X 是登录状态，把登录状态存下来，以后还能用
2）用更轻的浏览器在后台同时抓：博客文章、Twitter 公开搜索、GitHub 更新说明
3）再回到我的浏览器，把三批内容整理成一条长推文发出去
整个过程只在最后发帖时用到我的浏览器，其余时候都别弹窗、别打扰我。
```

*English prompt*

```
Research a competitor for me: their official blog, their public Twitter activity, and their GitHub release notes — then post a summary to X. Do it in three steps: 1) Hook into the browser I normally use, confirm I'm logged into X, and save that login for later. 2) Use the lighter browser to scrape in the background: blog posts, public Twitter search, and GitHub release notes. 3) Come back to my browser, weave the three into one long thread, and post it. Only the final post touches my browser; the rest stays window-free and out of my way.
```

---

### 5. 🧪 被挡住了，就让人来帮一次

*When blocked, get a human to help once*

- **难度**: 🔴 Hard
- **技术栈**: 后台被拦 + 人工过一次 + 存下登录 / background blocked + one human pass + save login

**描述**: 后台跑被拦住时，换成有窗口的模式，让人手动过一下验证码、登录一次；然后把登录状态存下来，之后继续后台跑。升级一次能管很久。

*When the background run gets blocked, switch to a visible window so a person can clear the captcha and log in once; save that login and keep running in the background afterwards. One escalation goes a long way.*

**Prompt**:

```
去抓 LinkedIn 上一家公司的“关于”页面。它认得出后台浏览器，所以要分步来：
1）先用后台模式试一下，很可能被验证码或安全拦截挡住
2）换成有窗口的模式，让我手动过验证、登录一次
3）登录成功后，把登录状态存下来
4）以后再抓直接复用这份登录状态，继续在后台跑
一次人工帮忙，后面很多次都能省事。
```

*English prompt*

```
Scrape the about page of a company on LinkedIn. It can tell a background browser apart, so go step by step: 1) Try the background mode first — it will likely hit a captcha or security check. 2) Switch to a visible window and let me clear the check and log in once. 3) After logging in, save the login state. 4) On future runs, reuse that login and keep working in the background. One bit of human help saves many later runs.
```

---

### 6. 🖥️ 三种浏览器同时开，比一比

*Open three browsers at once and compare*

- **难度**: 🔴 Hard
- **技术栈**: 三种浏览器同时开 + 截图 + 对比 / three browsers at once + screenshots + compare

**描述**: 同一个网页，分别用 Chrome、Brave 和那个更轻的浏览器打开，比比谁加载快、图片有没有少、报出来的身份有什么不同，看看你的东西在不同浏览器上表现如何。

*Open the same page in Chrome, Brave, and the lighter browser, then compare which loads fastest, whether any images go missing, and how each one reports its identity — a check of how your site behaves across browsers.*

**Prompt**:

```
同时用 Chrome、Brave 和那个更轻的浏览器打开 https://news.ycombinator.com。
每个都记下：它对外报出的身份、页面标题、首屏加载用了多久，再各截一张图。
最后对比：身份有没有差别、加载快慢、有没有哪个浏览器页面没渲染出来或缺了内容。
（那个更轻的浏览器不属于 Chrome 系，报出的身份会明显不一样，这是最容易看出的差别）
```

*English prompt*

```
Open https://news.ycombinator.com in Chrome, Brave, and the lighter browser at the same time. For each, note how it identifies itself, the page title, how long the first screen took to load, and take a screenshot. Then compare: any difference in identity, which loaded faster, and whether any browser failed to render or came up missing content. (The lighter browser isn't Chrome-based, so its reported identity clearly differs — the easiest difference to spot.)
```

---

### 7. 🔌 连上别人已经开好的专用浏览器

*Hook into a dedicated browser that's already running*

- **难度**: 🟡 Medium
- **技术栈**: 找到开着的浏览器 + 直接连上 + 抓数据 / find running browser + connect + scrape

**描述**: 如果已经有人在服务器上专门开了一个用于自动化的浏览器(有自己独立的登录状态)，直接连上去用就行：不用再开新进程、不开新窗口，也不碰你平时用的浏览器。

*If someone already runs a dedicated automation browser on a server (with its own separate login), just connect to it: no new process, no new window, and it never touches the browser you normally use.*

**Prompt**:

```
运维同事已经在服务器上开好了一个专门用于自动化的浏览器，有自己独立的登录状态，窗口一直开着。
先找到这个已经开着的浏览器，直接连上去，别再新开一个。
连上后照常打开页面、抓数据、取结果。
好处是：不用多开进程、不弹新窗口、不碰同事平时用的浏览器，登录状态也一直保留。
```

*English prompt*

```
A colleague in ops already has a dedicated automation browser running on the server, with its own separate login and the window kept open. Find that already-running browser and connect straight to it — don't launch a new one. Then navigate, scrape, and pull data as usual. The upside: no extra process, no new window, no touching their everyday browser, and the login state stays intact.
```

---

### 8. 💼 Boss 直聘登录后搜职位、截图采集

*Log in to Boss Zhipin, search jobs, screenshot*

- **难度**: 🔴 Hard
- **技术栈**: 连上已登录的浏览器 + 搜索 + 截图采集 / logged-in browser + search + screenshot and scrape

**描述**: Boss 直聘对后台浏览器很敏感，直接后台打开多半会被要求登录。用那个能防检测的浏览器手动登录一次，连上去以后带着你的登录状态，把整套抓取流程跑完。

*Boss Zhipin is very sensitive to background browsers and will usually demand a login. Log in once in the anti-detection browser, connect to it, and run the whole scrape with your existing login.*

**Prompt**:

```
⚠️ 先请你手动准备（不准备就跑不下去）：打开那个能防检测的浏览器，登录 Boss 直聘（https://www.zhipin.com），窗口别关。
连上这个已经登录的浏览器，搜索关键词「浏览器」。
对搜索结果里的每个职位，打开详情页、截图，并记下职位名、薪资、公司、工作地点、经验要求。
最后给我一份汇总表（Markdown 表格 + JSON），每个职位配上对应的截图文件名。
跑完就断开连接，但别关掉浏览器。
翻页多了如果弹出滑块验证，提醒我手动过一下再继续。
```

*English prompt*

```
⚠️ Please set this up by hand first, or it can't run: open the anti-detection browser, sign in to Boss Zhipin at https://www.zhipin.com, and keep the window open. Connect to that logged-in browser and search for「浏览器」. For every job in the results, open its detail page, take a screenshot, and record the title, salary, company, location, and experience required. Give me a summary (Markdown table + JSON) listing each job's key info and its screenshot file. Disconnect when done, but don't close the browser. If a slider check appears after paging a lot, remind me to clear it once, then continue.
```

---

## 🎛️ 按页面实际版式定位内容

*Locate content by its on-screen layout*

按元素在屏幕上的实际位置和大小来找,比如多宽、多高、靠左还是靠右、里面有多少字。
不看元素的名字,页面改版了也不容易失效。

*Find elements by their on-screen position and size — how wide, how tall, left or right, how much text they hold.
You don't rely on element names, so a redesign won't easily break it.*

共 **7** 个案例

### 1. 🛒 自动认出商品主图

*Auto-detect the product hero image*

- **难度**: 🟡 Medium
- **技术栈**: 按宽度找图 + 认出主图 + 报出尺寸 / Find by width + spot hero + report size

**描述**: 按图片的宽度来找,直接捞到那张最大的主图,不用猜它的样式名。

*Find the image by its width and grab the biggest one — no need to guess its style name.*

**Prompt**:

```
打开 https://www.amazon.com/s?k=wireless+headphones,这是亚马逊搜「无线耳机」的结果页。
页面里图片很多,主图通常最大。
帮我把最大的那张主图找出来。
告诉我它的图片地址和实际宽度、高度。
```

*English prompt*

```
Open https://www.amazon.com/s?k=wireless+headphones — Amazon's results for "wireless headphones".
The page has many images, and the hero image is usually the biggest.
Find that biggest image.
Tell me its image address plus its actual width and height.
```

---

### 2. 📐 找到新闻页的正文主栏

*Locate the main story column*

- **难度**: 🟡 Medium
- **技术栈**: 按版式筛选 + 三个条件同时命中 + 报出选择器 / Filter by layout + three traits at once + report the selector

**描述**: 正文主栏通常又宽、又靠左、文字又多。把这三个特点合在一起,就能把它找出来。

*The main column is usually wide, left-aligned, and text-heavy. Put all three traits together to find it.*

**Prompt**:

```
打开 https://www.theguardian.com/international,这是《卫报》国际版首页。
正文主栏通常又宽、又靠左、文字又多。
请用 X-SQL + PowerCSS 按版式筛选:在 div 里找宽度大于 400、左边距大于 100、文字超过 500 字的元素。
告诉我命中元素的宽度、左边缘位置、字符数,以及它对应的 CSS 选择器。
```

*English prompt*

```
Open https://www.theguardian.com/international — the Guardian's international homepage.
The main story column is usually wide, left-aligned, and text-heavy.
Use X-SQL + PowerCSS to filter by layout: among divs, keep those wider than 400px, with a left edge beyond 100px, and more than 500 characters of text.
Tell me the matched element's width, left edge, character count, and its CSS selector.
```

---

### 3. 🔗 分清导航链接和正文链接

*Tell nav links from story links*

- **难度**: 🟡 Medium
- **技术栈**: 分开两类链接 + 各自数一数 + 对比位置 / Split link types + count each + compare position

**描述**: 导航栏的链接一般靠左、挨得密,正文新闻链接则相反。按位置和排列疏密就能把两类分开。

*Navigation links usually sit far left and pack together, while story links are the opposite. Use position and spacing to split them.*

**Prompt**:

```
打开 https://news.ycombinator.com,这是 Hacker News 的首页。
页面上的链接分两类:一类是顶部导航,一类是正文新闻标题。
帮我把两类分开数一数:各自有多少个、文字一般多长。
每类各列前 5 条,比比它们在位置和宽度上有什么不一样。
```

*English prompt*

```
Open https://news.ycombinator.com — the Hacker News homepage.
Links fall into two kinds: top navigation and story titles.
Split them and count each: how many, and how long the text usually is.
List the top 5 from each and compare how they differ in position and width.
```

---

### 4. 🧹 去掉杂块只留正文

*Drop clutter, keep the content*

- **难度**: 🟡 Medium
- **技术栈**: 去掉杂块 + 留下正文 + 核对条目 / Drop clutter + keep content + check entries

**描述**: 排除那些图片和链接多、但没什么文字的小块,只留下真正有内容的块,比如新闻标题和评论。

*Skip the small blocks that are mostly images and links with little text, and keep only blocks with real content, like story titles and comments.*

**Prompt**:

```
打开 https://news.ycombinator.com,这是 Hacker News 的首页。
页面上有很多小块:有的只是图片,有的只是导航,有的没几个字。
帮我把这些杂块去掉,只留真正有内容的块,比如新闻标题和评论。
取内容最多的前 5 块,看看是不是刚好对上 5 条新闻。
```

*English prompt*

```
Open https://news.ycombinator.com — the Hacker News homepage.
The page has many small blocks — some are just images, some just navigation, some barely any text.
Drop that clutter and keep only blocks with real content, like story titles and comments.
Take the top 5 blocks by content and see whether they line up with 5 stories.
```

---

### 5. 📱 数一数商品排了几列

*Count the product columns*

- **难度**: 🔴 Hard
- **技术栈**: 调整窗口 + 量宽度数列 + 对比大小屏 / Resize window + measure columns + compare sizes

**描述**: 把亚马逊搜索页调成电脑窗口大小,看看商品排了几列;再把窗口缩成手机大小,对比列数怎么变。

*Set the store's search page to a desktop window size and see how many columns the products form; then shrink it to phone size and compare.*

**Prompt**:

```
打开 https://www.amazon.com/s?k=laptop,这是亚马逊搜「笔记本」的结果页。
先把浏览器窗口调成 1440x900 的电脑大小。
看看商品卡片排成了几列,量一量它们的宽度,算出一个中间宽度。
再把窗口缩成 375x667 的手机大小,重复量一遍。
对比两种窗口大小下,列数和宽度怎么变化。
```

*English prompt*

```
Open https://www.amazon.com/s?k=laptop — Amazon's results for "laptop".
First set the browser window to 1440x900, a desktop size.
See how many columns the product cards form, measure their widths, and work out a middle width.
Then shrink the window to 375x667, a phone size, and measure again.
Compare how the column count and widths change.
```

---

### 6. 🎁 一次认出所有商品卡

*Find all the product cards at once*

- **难度**: 🔴 Hard
- **技术栈**: 认出商品卡 + 数出数量 + 报出特征 / Spot product cards + count them + report traits

**描述**: 商品卡一般有一张图、适量文字、大小也比较固定。把这几个特点合在一起,一次就能把它们都抓出来。

*A product card usually has one image, a bit of text, and a fairly fixed size. Combine those traits to catch them all in one go.*

**Prompt**:

```
打开 https://www.amazon.com/s?k=headphones,这是亚马逊搜「耳机」的结果页。
先把浏览器窗口调成 1440x900 的电脑大小。
商品卡一般有一张图、一些文字,大小也比较固定,帮我把它们一次都找出来。
告诉我找到多少张商品卡,前 3 张各自多大、有多少字。
如果一个都没找到,可能是窗口太小,调大窗口再试一次。
```

*English prompt*

```
Open https://www.amazon.com/s?k=headphones — Amazon's results for "headphones".
First set the browser window to 1440x900, a desktop size.
Product cards usually have one image, some text, and a fairly fixed size — find them all at once.
Tell me how many cards you found, and how big the first 3 are and how much text they hold.
If nothing turns up, the window may be too small — enlarge it and try again.
```

---

### 7. 🔄 主图找法依次兜底

*Try hero-image methods in turn*

- **难度**: 🔴 Hard
- **技术栈**: 依次尝试 + 找出主图 + 说明原因 / Try in order + grab hero + explain why

**描述**: 先按稳定的样式名找主图,找不到再改用图片在屏幕上的大小来找,一层层兜底,尽量都能拿到。

*First try the stable style name, and if that fails, fall back to the image's on-screen size — a chain of methods that keeps working.*

**Prompt**:

```
打开 https://www.amazon.com,随便找一个你熟悉的商品页。
帮我把商品主图找出来,可以按顺序多试几种办法:
1) 先按页面里最常见的那个位置找
2) 再按另一种常见位置找
3) 再按图片在屏幕上够大来找
4) 最后按图片面积够大来找
告诉我到底哪种办法真正找到了,前面的办法为什么没找到。
```

*English prompt*

```
Open https://www.amazon.com and pick any product page you know.
Find the hero image, trying several methods in order:
1) the most common spot on the page
2) another common spot
3) images that are big enough on screen
4) images with a large overall area
Tell me which method actually found it, and why the earlier ones missed.
```

---

## 🎬 视频网站实操

*Hands-on with video sites*

从基础的播放、暂停、拖动进度，到查看字幕和收集视频信息，全部在公开视频站上练手，开箱即用。

*From basic play, pause, and seek to reading subtitles and collecting video info — all practiced on open video sites, ready to use.*

共 **6** 个案例

### 1. ▶️ 练习控制网页里的视频播放

*Practice controlling video playback*

- **难度**: 🟢 Easy
- **技术栈**: 打开视频 + 播放控制 + 读取信息 / open video + control playback + read info

**描述**: 打开一个示例视频页，练习播放、暂停、跳到中间、静音、调音量这些基本操作。

*Open an example video page and practice play, pause, jumping to the middle, muting, and adjusting volume.*

**Prompt**:

```
打开 https://www.w3schools.com/html/html5_video.asp，等页面加载完。
找到页面上的视频，先读它的地址、时长、画面宽高、是否暂停、是否静音、音量。
点播放，等 1 秒，看看进度是不是往前走了。
再暂停，跳到视频一半的位置，确认已经停住，再切一次静音、把音量调到一半。
结束告诉我：这个视频分辨率多少、时长多少秒、刚跳到了第几秒。
```

*English prompt*

```
Open https://www.w3schools.com/html/html5_video.asp and wait for it to load.
Find the video on the page and read its address, duration, width and height, paused state, muted state, and volume.
Click play, wait 1 second, and check whether the progress moved forward.
Pause, jump to the halfway point, confirm it stopped, then toggle mute and set the volume to half.
Finally tell me the video's resolution, its duration in seconds, and the second you jumped to.
```

---

### 2. 🎞️ 批量收集视频信息并按格式分类

*Collect video info in bulk, sorted by format*

- **难度**: 🟢 Easy
- **技术栈**: 打开页面 + 逐个收集 + 分类成表 / open page + collect each + sort into table

**描述**: 打开一个开源影片下载站，把每部片子的下载地址、分辨率、文件大小都收集下来，整理成一份清单。

*Open an open-source film download site, collect each film's download links, resolution, and file size, and put it all into a catalog.*

**Prompt**:

```
打开 https://test-videos.co.uk，等页面完全加载。
找出所有带视频下载链接的卡片（比如 Big Buck Bunny、Sintel）。
每个卡片收集：影片标题、所有下载链接（MP4、WebM、MOV 等），再从链接文字里读出分辨率和文件大小。
整理成 JSON 文件 test_videos_catalog.json，每部片子列出标题和它各版本的格式、分辨率、大小、地址。
最后告诉我：一共有几部开源电影、哪部总大小最大、哪部格式最多。
```

*English prompt*

```
Open https://test-videos.co.uk and wait for it to fully load.
Find every card that has video download links (Big Buck Bunny, Sintel, and so on).
For each card collect the title and all download links (MP4, WebM, MOV...), then read the resolution and file size from the link text.
Save as test_videos_catalog.json, each film with its title and each version's format, resolution, size, and URL.
Finally tell me how many open-source films there are, which has the largest total size, and which has the most formats.
```

---

### 3. 🏛️ 视频站搜索翻页并收集详情

*Search a video site, page through, collect details*

- **难度**: 🟡 Medium
- **技术栈**: 搜索翻页 + 详情收集 + 数据核对 / search & page + collect details + cross-check

**描述**: 在互联网档案馆的电影区搜索、翻页、进详情页，收集标题、上传者、年份、时长、播放次数和可下载的文件；最后再用网站后台返回的数据核对一遍前 5 条。

*On Internet Archive's movie section, search, page through, and open detail pages to collect title, uploader, year, duration, play count, and downloadable files — then double-check the top 5 against the site's own data feed.*

**Prompt**:

```
打开 https://archive.org/details/movies（互联网档案馆电影区）。
在搜索框输入「NASA space shuttle」搜索，往后翻 3 页，收集前 50 个结果的标题、缩略图地址、条目编号、年份、播放或下载次数。
挑前 3 个点进详情页，收集标题、描述开头一段、视频地址或下载入口，以及页面上能下载的所有格式。
再用网站后台返回的数据核对前 5 个，看编号对不对得上、标题有没有差异。
结果存成 video_search_results.json 和 cross_validation_report.md。
```

*English prompt*

```
Open https://archive.org/details/movies (Internet Archive's movie section).
Type "NASA space shuttle" into the search box, page forward 3 pages, and collect the first 50 results: title, thumbnail URL, item ID, year, and play or download count.
Open the first 3 detail pages and collect the title, the opening of the description, the video or download entry, and every downloadable format on the page.
Then double-check the top 5 against the site's own data feed to see whether the IDs line up and the titles differ.
Save as video_search_results.json and cross_validation_report.md.
```

---

### 4. 📜 收集视频的作者许可和多格式

*Collect video authors, licenses, and formats*

- **难度**: 🟡 Medium
- **技术栈**: 分类浏览 + 文件收集 + 数据核对 / browse category + collect files + cross-check

**描述**: 在维基共享资源里浏览视频分类，进几个文件页，收集作者、许可协议、描述和所有能下载的格式；再用网站后台数据核对一遍。

*Browse a video category on Wikimedia Commons, open a few file pages, and collect author, license, description, and every downloadable format — then verify against the site's own data.*

**Prompt**:

```
打开 https://commons.wikimedia.org/wiki/Category:Videos，等页面加载完（内容没出来就往下滚一滚）。
找出前 10 个视频文件的链接，记下文件名和缩略图标题。
挑 3 个文件页点进去，每个收集：文件标题、作者、许可协议、描述开头一段，以及页面上能下载的所有格式和各自直接下载地址。
再用网站后台返回的数据核对这 3 个文件，看地址和元信息对不对得上。
结果存成 wikimedia_video_metadata.json，另外列出这 3 个视频各自可用的格式。
```

*English prompt*

```
Open https://commons.wikimedia.org/wiki/Category:Videos and wait for it to load (scroll a bit if content is missing).
Find the first 10 video file links and note each filename and thumbnail caption.
Open 3 of the file pages and, for each, collect the title, author, license, the opening of the description, and every downloadable format with its direct link.
Then double-check these 3 files against the site's own data feed to see whether the links and info match.
Save as wikimedia_video_metadata.json and also list the available formats for each of the 3 videos.
```

---

### 5. 🌐 逛视频社区看频道和播放

*Browse a video community's channels and player*

- **难度**: 🔴 Hard
- **技术栈**: 浏览频道 + 控制播放 + 收集信息 / browse channels + control player + collect info

**描述**: 打开一个开源视频社区，浏览首页和频道，进视频详情页控制播放，收集标题、频道名、描述、标签、评论数；再用网站后台数据核对一遍。

*Open an open-source video community, browse its homepage and channels, control playback on a detail page, and collect title, channel, description, tags, and comment count — then verify against the site's own data.*

**Prompt**:

```
打开 https://joinpeertube.org，在实例列表里挑一个英文界面的公开站点（比如 https://peertube.social 或 https://tilvids.com），进入它的首页。
收集首页前 10 个视频的标题、缩略图地址、时长、频道名、上传日期、观看数。
点进一个频道，看它的视频列表，告诉我这个频道一共多少视频、最新一个的标题和发布日期。
再点进一个视频详情页，读标题、描述开头一段、标签、频道、评论数；然后播放、等 2 秒、暂停，记下当前进度、总时长和画面分辨率。
最后用网站后台返回的数据核对前 5 个，看数量和标题对不对得上。
结果存成 peertube_video_list.json 和 channel_info.json。
```

*English prompt*

```
Open https://joinpeertube.org, pick a public instance with an English UI (for example https://peertube.social or https://tilvids.com), and go to its homepage.
Collect the top 10 videos: title, thumbnail URL, duration, channel name, upload date, view count.
Open a channel, look at its list, and tell me how many videos it has and the latest video's title and publish date.
Open a video detail page, read the title, the opening of the description, tags, channel, and comment count; then play, wait 2 seconds, pause, and note the current position, total duration, and resolution.
Finally double-check the top 5 against the site's own data feed to see whether the counts and titles match.
Save as peertube_video_list.json and channel_info.json.
```

---

### 6. 📡 看流媒体视频的音轨和字幕

*Inspect a streaming video's audio and subtitles*

- **难度**: 🔴 Hard
- **技术栈**: 打开视频 + 查看音轨 + 读取字幕 / open video + read tracks + load subtitles

**描述**: 在流媒体播放演示页里选一个测试视频，播放并查看它有几路声音、几档清晰度、几条字幕，以及字幕里有多少条内容。

*On a streaming player demo page, pick a test video, play it, and inspect how many audio tracks, quality levels, and subtitles it has — plus how many lines the subtitles contain.*

**Prompt**:

```
打开 https://shaka-player-demo.appspot.com/demo/，选一个测试视频（比如 Sintel 或 Big Buck Bunny）。
等播放器加载好，播放 3 秒再暂停，记下当前进度和缓冲情况。
看看这个视频有几条字幕轨、分别什么语言；再看它有几档清晰度、几路声音。
找出这个视频的播放清单地址，读出里面信息：分辨率几档、码率多少、声音几路。
最后打开第一条字幕，告诉我它里面有多少条字幕内容。
结果存成 streaming_manifest_analysis.md 和 subtitle_tracks.json。
```

*English prompt*

```
Open https://shaka-player-demo.appspot.com/demo/ and pick a test video (Sintel or Big Buck Bunny, say).
Once the player loads, play for 3 seconds, pause, and note the current position and buffering state.
See how many subtitle tracks it has and in which languages, and how many quality levels and audio tracks it has.
Find the video's streaming playlist address and read the details: how many resolutions, what bitrates, how many audio tracks.
Finally open the first subtitle and tell me how many lines it has.
Save as streaming_manifest_analysis.md and subtitle_tracks.json.
```

---

## 💻 开发日常辅助

*Everyday developer help*

从找答案、写代码到提合并请求，让助手在你真实的开发流程里帮忙。

*From finding answers and writing code to opening pull requests, let the assistant help inside your real dev workflow.*

共 **8** 个案例

### 1. 🔁 自动帮你看一个代码合并请求

*Auto-review a pull request*

- **难度**: 🔴 Hard
- **技术栈**: 打开请求 + 读改动 + 给意见 / open request + read changes + comment

**描述**: 打开一个待合并的请求，读改动，逐个文件给一句意见，最后说能不能合。

*Open a pending pull request, read the changes, leave a one-line note on each file, and say whether it is ready to merge.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4/pulls，找到最新一个还开着（未合并）的合并请求。
进去先读标题和描述，说说它想做什么。
再切到改动的文件，把每处改动读一遍，给每个文件写一句话意见。
最后用一句话判断：这个请求能不能合、还需要改什么。
（只要告诉我就行，不要真的提交评论。）
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4/pulls and find the latest open (unmerged) request.
Read the title and description and say what it is trying to do.
Switch to the changed files, read each change, and write a one-line note for every file.
Finish with a one-line verdict: can it merge, and what still needs fixing.
(Just tell me — do not actually submit comments.)
```

---

### 2. 🧪 在线做一道题并提交

*Solve a problem online and submit it*

- **难度**: 🔴 Hard
- **技术栈**: 打开题目 + 填入答案 + 提交结果 / open problem + fill answer + submit

**描述**: 打开一道题，在代码框里填入答案，点运行看结果，通过后再提交。

*Open a problem, type the answer into the code box, run it to check, and submit once it passes.*

**Prompt**:

```
打开 https://leetcode.cn/problems/two-sum/description/，等页面加载完。
在代码编辑框里用 Python 写好这道题的答案（用一张表记录见过的数字就行）。
点运行，告诉我测试结果（应该能通过）。
通过的话再点提交，告诉我提交状态和运行耗时排名。
```

*English prompt*

```
Open https://leetcode.cn/problems/two-sum/description/ and wait for it to load.
Type the answer to this problem in Python into the code box (a simple lookup table of numbers seen so far will do).
Click Run and tell me the test result (it should pass).
If it passes, click Submit and tell me the status and runtime rank.
```

---

### 3. 🔍 搜索编程问题找最佳答案

*Search a coding question and get the best answer*

- **难度**: 🟢 Easy
- **技术栈**: 搜索打开 + 阅读答案 + 提炼要点 / search & open + read answer + summarise

**描述**: 搜一个编程问题，点进第一个结果，把被采纳答案里的代码和核心意思提炼出来。

*Search a coding question, open the top result, and pull out the accepted answer's code and the gist of it.*

**Prompt**:

```
打开 https://stackoverflow.com，搜「Python asyncio gather vs as_completed」。
点进第一个结果，告诉我：问题标题是什么、得票最高的答案是谁写的。
被采纳的答案里一共几段代码。
再用一句话概括被采纳的答案在讲什么。
```

*English prompt*

```
Open https://stackoverflow.com and search "Python asyncio gather vs as_completed".
Click the first result and tell me: the question title and who wrote the highest-voted answer.
How many code blocks are in the accepted answer.
Then summarize in one sentence what the accepted answer is saying.
```

---

### 4. 📝 在线写个小页面看效果

*Build a tiny page online and preview it*

- **难度**: 🔴 Hard
- **技术栈**: 打开编辑器 + 分栏填写 + 预览验证 / open editor + fill panels + check preview

**描述**: 打开一个在线编辑器，分别填好页面结构、样式和交互，实时预览效果。

*Open an online editor, fill in the page structure, styling, and interaction separately, and watch the live preview.*

**Prompt**:

```
打开 https://codepen.io/pen/，做一个小例子：
页面部分放一个标题和一个「点我」按钮。
样式部分做点基础美化（内容居中、按钮加点内边距、标题变蓝）。
交互部分让点按钮时弹出一条提示消息。
预览出来后，确认标题文字对、按钮能点、点了会弹提示。
```

*English prompt*

```
Open https://codepen.io/pen/ and build a small example:
In the page part, add a heading and a "Click me" button.
In the style part, add some basic polish (center the content, pad the button, make the heading blue).
In the interaction part, make the button show a popup message when clicked.
Once the preview shows, confirm the heading text is right, the button is clickable, and clicking shows the popup.
```

---

### 5. 📚 查一个接口文档并抄示例

*Look up a doc page and copy the example*

- **难度**: 🟢 Easy
- **技术栈**: 搜索文档 + 读懂参数 + 取示例 / search docs + read params + copy example

**描述**: 在文档站搜一个接口，读懂它的参数，把页面里的示例代码原样拿下来，再看看浏览器支持情况。

*Search a docs site for what you need, understand its parameters, copy the example code as-is, and check browser support.*

**Prompt**:

```
打开 https://developer.mozilla.org/，在搜索框搜「IntersectionObserver」，进入它的说明页。
告诉我它的三个参数（root、rootMargin、threshold）分别什么意思。
把页面里第一段示例代码原样给我。
再说说它现在在 Chrome、Firefox、Safari、Edge 上都支持吗。
```

*English prompt*

```
Open https://developer.mozilla.org/ and search "IntersectionObserver", then open its doc page.
Tell me what its three parameters (root, rootMargin, threshold) each mean.
Give me the first example code block on the page as-is.
Then tell me whether it is supported today in Chrome, Firefox, Safari, and Edge.
```

---

### 6. 🗒️ 整理最近两个版本的更新说明

*Draft release notes for the last two versions*

- **难度**: 🟡 Medium
- **技术栈**: 对比版本 + 分类改动 + 生成草稿 / compare versions + sort changes + draft notes

**描述**: 打开仓库的版本发布页，对比最近两个版本之间的变化，按新功能、修复、杂项分好类，写成一份更新说明草稿。

*Open a repo's releases page, compare the last two versions, and sort the changes into features, fixes, and chores as a release-note draft.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4/releases，告诉我最近两个版本各自的版本号和发布日期。
对比这两个版本之间的改动（页面上能看到的话）。
按「新功能」「修复」「杂项」三类，写成一份更新说明草稿。
如果发布页看不到改动列表，就点进对比页面自己读一遍。
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4/releases and tell me the version numbers and dates of the last two releases.
Compare the changes between the two versions (if visible on the page).
Draft release notes split into "New features", "Fixes", and "Chores".
If the release page does not show the change list, open the compare page and read it yourself.
```

---

### 7. 📊 查最近一次构建失败的原因

*Find why the latest build failed*

- **难度**: 🟡 Medium
- **技术栈**: 翻找记录 + 定位错误 + 判断原因 / open build + find error + judge cause

**描述**: 打开仓库的自动构建页，找到最近一次失败，翻出失败任务的日志，告诉你哪一步出了什么错、大概是什么原因。

*Open a repo's build page, find the latest failure, pull the failed job's log, and tell you which step broke and likely why.*

**Prompt**:

```
打开 https://gitee.com/platon.AI/Browser4/actions，找到最近一次失败的自动构建（标红叉的）。
进去告诉我：这次构建叫什么、在哪个分支触发、有几个步骤失败了。
点进第一个失败的步骤，滚到最下面，把最后 30 行记录抓下来。
再用一句话判断这次失败原因（代码写错、测试没过、网络问题、超时，还是别的）。
```

*English prompt*

```
Open https://gitee.com/platon.AI/Browser4/actions and find the latest failed automated build (the red X).
Tell me the build's name, which branch triggered it, and how many steps failed.
Open the first failed step, scroll to the bottom, and grab the last 30 lines of the record.
Then judge in one sentence why it failed (code error, failing tests, network, timeout, or something else).
```

---

### 8. 💣 从零写一个能玩的扫雷

*Write a playable Minesweeper from scratch*

- **难度**: 🟡 Medium
- **技术栈**: 本地建文件 + 写游戏逻辑 + 自检 / create files + code the game + self-check

**描述**: 让助手在工作目录里从零写好页面、样式和逻辑三个文件，组合起来就是一个能玩的扫雷：左键揭格、右键插旗、计时、空白自动扩散、判输赢。

*Have the assistant create three files — page, styling, and logic — that together form a playable Minesweeper: left-click to reveal, right-click to flag, a timer, auto-expand on blanks, and win/loss detection.*

**Prompt**:

```
在工作目录下新建一个 minesweeper 文件夹，写三个文件：index.html、style.css、game.js，组合起来就是一个能玩的扫雷网页。
具体要求：
9×9 棋盘，10 颗雷，第一次点击之后才布雷，保证第一下不踩雷。
左键揭格，右键插旗。
揭开空白格（周围一颗雷都没有）时自动向四周扩散。
顶部显示剩余雷数、一个重来按钮、按秒走的计时器。
踩雷就结束，揭开所有非雷格就获胜，两种情况都停表；用深色主题，三个文件分开放。
不用打开任何网站，就在本地写文件。
```

*English prompt*

```
Create a minesweeper folder in the working directory and write three files — index.html, style.css, and game.js — that together make a playable Minesweeper page.
Requirements:
A 9×9 board with 10 mines, placed only after the first click so the first click is never a mine.
Left-click reveals a cell, right-click plants a flag.
Revealing a blank cell (no mines around it) auto-expands to its neighbors.
The top shows the remaining mine count, a restart button, and a seconds timer.
Hitting a mine ends the game; revealing every non-mine cell wins; the timer stops in both cases; use a dark theme and keep the three files separate.
Do not open any website — just write the files locally.
```

---

