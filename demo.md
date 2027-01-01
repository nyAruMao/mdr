# mdr · 阅读示例

行内公式 $e^{i\pi} + 1 = 0$ 和 \(\alpha^2 + \beta^2 = 1\) 可以和 **中文**、*italic*、`inline code` 一起阅读。

## 等差数列

$$
\sum_{k=1}^{n} k = \frac{n(n+1)}{2}
$$

> 按 **v** 选择文字，用 **h / l** 扩选，再按 **y** 复制。两版都支持鼠标拖选，选区会实时更新。

## 正弦和余弦

![正弦（绿色）和余弦（橙色）曲线](waves.png)

| 函数 | 颜色 | $x = 0$ | $x = \pi/2$ |
| :--- | :--- | ------: | ----------: |
| $\sin x$ | 绿色 | 0 | 1 |
| $\cos x$ | 橙色 | 1 | 0 |

\[
R(\theta) = \begin{pmatrix}
\cos\theta & -\sin\theta \\
\sin\theta & \cos\theta
\end{pmatrix}
\]

## 阅读操作

- 用 **j / k** 或上下方向键移动。
- 输入 `/公式` 之后回车，按 **n** 或 **N** 在命中处之间跳转。
- 按 **V** 选择整行（终端）或整块（浏览器），按 **Esc** 取消。
- 用 **[ / ]** 跳到相邻标题。
  - 终端按 **O** 切换到浏览器继续阅读，按 **q** 直接退出。浏览器右上角可以复制选区 ID。

---

```sh
# 在另一个终端查询当前选区
mdr --selection
# 代码中的公式保持原样
echo '$x_i^2$' | mdr -
```

[CommonMark 语法规范](https://spec.commonmark.org/) · [Kitty 图片协议](https://sw.kovidgoyal.net/kitty/graphics-protocol/)

## Mermaid 流程图

```mermaid
flowchart LR
    A[打开文档] --> B[建立索引]
    B --> C{进入视口？}
    C -->|是| D[渲染图表]
    C -->|否| E[保留源码]
```

## 复杂公式 {#formulas}

[回到等差数列](#等差数列) · [回到文首](#)

$$
f(x)=\begin{cases}
\sqrt[3]{x} & x\ge 0 \\
\frac{1}{1+\frac{1}{x^2}} & x<0
\end{cases}
$$

$$
\begin{aligned}
a &= x+y \\
b &= x-y
\end{aligned}
$$
