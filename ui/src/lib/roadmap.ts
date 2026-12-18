/**
 * Roadmap parsing, carried over verbatim from the old app: the API only exposes
 * the aggregate (`RoadmapSummary`), so the detail page fetches the markdown
 * source (`/api/projects/:id/doc`) and parses it client-side — same
 * sections, same tasks, same `Math.round(100 × done / total)` percentage.
 */
export interface RoadmapTask {
  label: string;
  done: boolean;
}

export interface RoadmapSectionParsed {
  title: string;
  tasks: RoadmapTask[];
}

export interface ParsedRoadmap {
  title: string;
  sections: RoadmapSectionParsed[];
  totalTasks: number;
  doneTasks: number;
  completionPercent: number;
  rawContent: string | null;
}

function extractTitle(content: string): string {
  const match = content.match(/^#\s+(.+)$/m);
  return match ? match[1].trim() : "";
}

function extractSections(content: string): RoadmapSectionParsed[] {
  const sections: RoadmapSectionParsed[] = [];
  const lines = content.split("\n");
  let currentSection: RoadmapSectionParsed | null = null;

  for (const line of lines) {
    const sectionMatch = line.match(/^##\s+(.+)$/);
    if (sectionMatch) {
      if (currentSection && currentSection.tasks.length > 0) {
        sections.push(currentSection);
      }
      currentSection = { title: sectionMatch[1].trim(), tasks: [] };
      continue;
    }

    if (!currentSection) continue;

    const taskMatch = line.match(/^-\s+\[([ x])\]\s*(.*)/);
    if (taskMatch) {
      currentSection.tasks.push({
        label: taskMatch[2].trim(),
        done: taskMatch[1] === "x",
      });
    }
  }

  if (currentSection && currentSection.tasks.length > 0) {
    sections.push(currentSection);
  }

  return sections;
}

/**
 * Parses the content of a roadmap file. `null` = no roadmap to display
 * (empty content). Raw mode (no literal checkbox): `sections = []`,
 * `rawContent` carried as-is.
 */
export function parseRoadmapContent(content: string): ParsedRoadmap | null {
  if (content.length === 0) return null;

  const hasCheckboxes = /^- \[[ x]\]/m.test(content);

  if (!hasCheckboxes) {
    return {
      title: extractTitle(content),
      sections: [],
      totalTasks: 0,
      doneTasks: 0,
      completionPercent: 0,
      rawContent: content,
    };
  }

  const title = extractTitle(content);
  const sections = extractSections(content);
  const allTasks = sections.flatMap((s) => s.tasks);
  const totalTasks = allTasks.length;
  const doneTasks = allTasks.filter((t) => t.done).length;
  const completionPercent = totalTasks > 0
    ? Math.round((doneTasks / totalTasks) * 100)
    : 0;

  return {
    title,
    sections,
    totalTasks,
    doneTasks,
    completionPercent,
    rawContent: null,
  };
}
