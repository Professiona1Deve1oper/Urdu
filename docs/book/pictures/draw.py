#!/usr/bin/env python3
"""Draws the pictures of the book from the data next to it: every NAME.json becomes NAME.png.

It needs matplotlib (pip install matplotlib). The data comes from the engine:
WRITE_BOOK=1 cargo test --test handbook
"""

import json
import pathlib
import sys

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.ticker import FuncFormatter, MaxNLocator

COLORS = ["#257de0", "#f47230", "#00b894", "#6a4ce2"]
TEXT, QUIET, GRID = "#191919", "#666666", "#e4e4e4"
plt.rcParams.update({"font.size": 11, "font.family": "DejaVu Sans", "text.color": TEXT,
                     "axes.edgecolor": GRID, "axes.labelcolor": QUIET, "xtick.color": QUIET, "ytick.color": QUIET})


def number(value, _=None):
    text = f"{value:,.10f}".rstrip("0").rstrip(".")
    return "0" if text == "-0" else text


def frame(data):
    figure, axes = plt.subplots(figsize=(8, 4.3), dpi=160)
    axes.set_title(data["title"], loc="left", fontsize=13, fontweight="bold", color=TEXT, pad=14)
    axes.set_xlabel(data.get("x", ""))
    axes.set_ylabel(data.get("y", ""))
    axes.spines[["top", "right", "left"]].set_visible(False)
    axes.grid(axis="y", color=GRID, linewidth=0.8)
    axes.set_axisbelow(True)
    axes.tick_params(length=0)
    axes.yaxis.set_major_formatter(FuncFormatter(number))
    return figure, axes


def lines(data):
    figure, axes = frame(data)
    alike = data.get("alike", False)
    for index, series in enumerate(data["series"]):
        xs, ys = zip(*series["points"])
        color = COLORS[0] if alike else COLORS[index]
        dash = "--" if series.get("dashed") else "-"
        axes.plot(xs, ys, dash, color=color, linewidth=1.3 if alike else 2, alpha=0.75 if alike else 1,
                  label=series["name"], solid_capstyle="round", solid_joinstyle="round")
    axes.xaxis.set_major_formatter(FuncFormatter(number))
    axes.xaxis.set_major_locator(MaxNLocator(8, steps=[1, 2, 5, 10]))
    if data.get("ticks"):
        axes.set_xticks([at for at, _ in data["ticks"]], [text for _, text in data["ticks"]])
    low, high = axes.get_ylim()
    if low < 0 < high:
        axes.axhline(0, color=QUIET, linewidth=1)
    for mark in data.get("marks", []):
        axes.plot(mark["x"], mark["y"], "o", color=TEXT, markersize=7, markeredgecolor="white", zorder=5)
        axes.annotate(mark["text"], (mark["x"], mark["y"]), xytext=mark.get("move", [8, 9]),
                      textcoords="offset points", fontsize=10, color=TEXT, ha=mark.get("align", "left"))
    if len(data["series"]) > 1 and not alike:
        if data.get("legend") == "below":
            place = {"loc": "upper center", "bbox_to_anchor": (0.5, -0.17), "ncol": 2}
        else:
            place = {"loc": data.get("legend", "best")}
        axes.legend(frameon=True, framealpha=1, edgecolor="white", **place)
    return figure


def bars(data):
    figure, axes = frame(data)
    names = [name for name, _ in data["bars"]]
    values = [value for _, value in data["bars"]]
    colors = [COLORS[0] if value >= 0 else COLORS[1] for value in values]
    drawn = axes.bar(names, values, color=colors, width=0.62)
    axes.bar_label(drawn, [number(value) for value in values], padding=3, fontsize=10, color=TEXT)
    axes.margins(y=0.14)
    if min(values) < 0:
        axes.axhline(0, color=QUIET, linewidth=1)
    return figure


def main():
    folder = pathlib.Path(__file__).parent
    wanted = sys.argv[1:]
    for file in sorted(folder.glob("*.json")):
        if wanted and file.stem not in wanted:
            continue
        data = json.loads(file.read_text())
        figure = bars(data) if "bars" in data else lines(data)
        figure.tight_layout()
        figure.savefig(file.with_suffix(".png"), metadata={"Software": None})
        plt.close(figure)
        print(file.stem)


if __name__ == "__main__":
    main()
