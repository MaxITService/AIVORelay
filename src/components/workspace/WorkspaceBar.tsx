import { ChevronLeft, ChevronRight, Minus, Plus } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  MAX_ZOOM,
  MIN_ZOOM,
  ZOOM_STEP,
  useWorkspaceZoomStore,
} from "@/lib/workspaceZoom";
import { useNavigationStore } from "@/stores/navigationStore";

/** Section title with back/forward, and the zoom control. Without a title, zoom only. */
export const WorkspaceBar = ({ title }: { title?: string }) => {
  const { t } = useTranslation();
  const { goBack, goForward, sectionHistory, sectionHistoryIndex } =
    useNavigationStore();
  const { zoom, setZoom } = useWorkspaceZoomStore();

  const labelled = (key: string) => ({
    type: "button" as const,
    title: t(key),
    "aria-label": t(key),
  });

  return (
    <header className="workspace-bar">
      {title && (
        <>
          <div className="workspace-history">
            <button
              {...labelled("workspace.back")}
              disabled={sectionHistoryIndex <= 0}
              onClick={goBack}
            >
              <ChevronLeft aria-hidden="true" />
            </button>
            <button
              {...labelled("workspace.forward")}
              disabled={sectionHistoryIndex >= sectionHistory.length - 1}
              onClick={goForward}
            >
              <ChevronRight aria-hidden="true" />
            </button>
          </div>
          <h1 title={title}>{title}</h1>
        </>
      )}
      <div className="workspace-zoom">
        <button
          {...labelled("workspace.out")}
          disabled={zoom <= MIN_ZOOM}
          onClick={() => setZoom(zoom - ZOOM_STEP)}
        >
          <Minus aria-hidden="true" />
        </button>
        <button
          type="button"
          className="workspace-zoom__value"
          title={t("workspace.reset")}
          onClick={() => setZoom(100)}
        >
          {`${zoom}%`}
        </button>
        <button
          {...labelled("workspace.in")}
          disabled={zoom >= MAX_ZOOM}
          onClick={() => setZoom(zoom + ZOOM_STEP)}
        >
          <Plus aria-hidden="true" />
        </button>
      </div>
    </header>
  );
};
